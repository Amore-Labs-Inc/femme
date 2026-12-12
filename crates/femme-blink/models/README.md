# Bundled models

Compiled into the crate with `include_bytes!` and read by `src/onnx.rs`.

| File | What | From | Licence |
|---|---|---|---|
| `face_detection_yunet_2023mar.onnx` | YuNet face detector with five landmarks (Wu et al., "YuNet: A Tiny Millisecond-level Face Detector", 2023), byte for byte as published | [OpenCV Zoo](https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet) | MIT |
| `eye_openness.onnx` | Reads how open an eye is (its eye aspect ratio: the lids' gap over the eye's width) from a 32x32 grey square; four convolutions, 4825 weights | trained for this crate: `../training/README.md` | the repository's |

sha256:

```
8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4  face_detection_yunet_2023mar.onnx
5f4a183df19bf323b385703eb59b32ae05e54c996acf1af794b4a11365718395  eye_openness.onnx
```

ONNX Runtime reads 0.02747238 from `eye_openness.onnx` for the check picture of
`../training/export.py`; `the_eye_network_reads_what_onnxruntime_reads` (`src/vision.rs`) holds the
crate's own engine to that number.

`fixtures/astronaut-160x120.bgr` (the tests' picture) is NASA's 1998 portrait of Eileen Collins,
which is in the public domain, cropped and shrunk; raw blue-green-red bytes, 160x120.
