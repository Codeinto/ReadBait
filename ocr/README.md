# OCR models

The OCR code lives in `convert_bench/rust/src/ocr/` (`rb-convert ocr`, pure Rust on `rten`).
This folder only holds its models, which are not in git:

- `det.onnx`: PP-OCRv5 mobile text detector ([PP-OCRv5_mobile_det_infer.onnx](https://huggingface.co/tamnvcc/PaddleOCRv5/resolve/main/PP-OCRv5_mobile_det_infer.onnx), renamed);
- `rec.onnx`, `dict.txt`: East Slavic recognizer, Russian + English ([monkt/paddleocr-onnx, languages/eslav](https://huggingface.co/monkt/paddleocr-onnx/tree/main/languages/eslav)).

`rb-convert` finds them here, or in the folder given by `--models` or `RB_OCR_MODELS`.
`feed_app/android/build.sh` puts them into the APK when they are here.

```sh
convert_bench/rust/target/release/rb-convert ocr scan.pdf out_dir   # options: rb-convert ocr
```
