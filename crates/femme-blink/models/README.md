# Bundled models

Compiled into the crate with `include_bytes!` and read by `src/onnx.rs`, byte for byte as their
authors publish them.

| File | What | From | Licence |
|---|---|---|---|
| `face_detection_yunet_2023mar.onnx` | YuNet face detector with five landmarks (Wu et al., "YuNet: A Tiny Millisecond-level Face Detector", 2023) | [OpenCV Zoo](https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet) | MIT |

sha256:

```
8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4  face_detection_yunet_2023mar.onnx
```

`fixtures/astronaut-160x120.bgr` (the tests' picture) is NASA's 1998 portrait of Eileen Collins,
which is in the public domain, cropped and shrunk; raw blue-green-red bytes, 160x120.
