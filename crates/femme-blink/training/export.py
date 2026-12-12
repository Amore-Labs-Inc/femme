"""Writes the trained eye network as `eye_openness.onnx`: plain Conv / Relu / MaxPool nodes, the batch
norms folded into the convolutions and the training's factor of four divided out, so the file gives
the eye aspect ratio itself. Checks that ONNX Runtime agrees with PyTorch, and prints the number the
crate's own engine must give for the same picture (`EXPORT_CHECK` in `src/vision.rs`).

usage: export.py <state.pt> <width> <out.onnx>
"""
import collections
import copy
import sys

import numpy as np
import onnx
import onnxruntime
import torch
import torch.nn as nn

STATE, WIDTH, OUT = sys.argv[1], int(sys.argv[2]), sys.argv[3]


def net(width):
    return nn.Sequential(
        nn.Conv2d(1, width, 3), nn.BatchNorm2d(width), nn.ReLU(), nn.MaxPool2d(2),
        nn.Conv2d(width, 2 * width, 3), nn.BatchNorm2d(2 * width), nn.ReLU(), nn.MaxPool2d(2),
        nn.Conv2d(2 * width, 3 * width, 3), nn.BatchNorm2d(3 * width), nn.ReLU(), nn.MaxPool2d(2),
        nn.Conv2d(3 * width, 1, 2))


trained = net(WIDTH)
trained.load_state_dict(torch.load(STATE))
trained.eval()

layers = []
parts = list(trained)
i = 0
while i < len(parts):
    if isinstance(parts[i], nn.Conv2d) and i + 1 < len(parts) and isinstance(parts[i + 1], nn.BatchNorm2d):
        conv, norm = parts[i], parts[i + 1]
        folded = nn.Conv2d(conv.in_channels, conv.out_channels, conv.kernel_size)
        scale = norm.weight.data / torch.sqrt(norm.running_var + norm.eps)
        folded.weight.data = conv.weight.data * scale.view(-1, 1, 1, 1)
        folded.bias.data = (conv.bias.data - norm.running_mean) * scale + norm.bias.data
        layers.append(folded)
        i += 2
    else:
        layers.append(copy.deepcopy(parts[i]))
        i += 1
layers[-1].weight.data /= 4.0
layers[-1].bias.data /= 4.0
plain = nn.Sequential(*layers).eval()

# The check picture: a ramp (pixel j is j/1023, each row turned 5 to the right) times |cos(0.37 j)|.
x = torch.linspace(0, 1, 1024).view(1, 1, 32, 32).roll(5, 3) * torch.cos(torch.arange(1024).view(1, 1, 32, 32) * 0.37).abs()
assert torch.allclose(trained(x) / 4.0, plain(x), atol=1e-5), (trained(x), plain(x))
torch.onnx.export(plain, x, OUT, input_names=["eye"], output_names=["openness"], opset_version=13, dynamo=False)

graph = onnx.load(OUT).graph
print("nodes", dict(collections.Counter(node.op_type for node in graph.node)),
      "weights", int(sum(np.prod(w.dims) for w in graph.initializer)), "bytes", len(open(OUT, "rb").read()))
theirs = onnxruntime.InferenceSession(OUT, providers=["CPUExecutionProvider"]).run(None, {"eye": x.numpy()})[0]
print(f"check picture: PyTorch {float(plain(x)):.8f}, ONNX Runtime {float(theirs.reshape(-1)[0]):.8f}")
