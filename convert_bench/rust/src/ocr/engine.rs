//! Pure-Rust PP-OCRv5 mobile inference engine powered by `rten` (AVX2 + ARM64 NEON, zero C++).
//!
//! Uses two compact mobile ONNX models (~12 MB total for Russian + English + digits + math):
//!   - `det.onnx`  (~4.6 MB): DBNet text-line detector
//!   - `rec.onnx`  (~7.6 MB): SVTR-LCNet East Slavic (RU + EN) recognizer
//!   - `dict.txt`  (~1.7 KB): character dictionary

use anyhow::{Context, Result, anyhow, bail};
use image::{RgbImage, imageops::FilterType};
use rten::Model;
use rten_tensor::{AsView, Layout, Tensor};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

/// One detected & recognized text line on a page (in original page pixel coordinates).
#[derive(Clone, Debug)]
pub struct TextLine {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub text: String,
    /// Calibrated mean character CTC confidence in 0.0..=1.0.
    pub conf: f32,
    /// Detector probability score in 0.0..=1.0.
    pub det_score: f32,
    /// Where each char of `text` was read: its x on the page (empty for layer lines).
    pub xs: Vec<f32>,
}

pub struct OcrEngine {
    det: Model,
    rec: Model,
    dict: Vec<String>,
    models_dir: PathBuf,
}

// DBNet detection parameters (tuned for book/paper scans on mobile CPU).
const DET_MAX_SIDE: u32 = 960;
const DET_THRESH: f32 = 0.30;
const DET_BOX_THRESH: f32 = 0.50;
const REC_HEIGHT: u32 = 48;
const REC_MAX_WIDTH: u32 = 3200;
const REC_BATCH: usize = 8;

/// Locates the `models/` directory (`det.onnx`, `rec.onnx`, `dict.txt`).
pub fn resolve_models_dir(explicit: Option<&Path>) -> Result<PathBuf> {
    let valid = |p: &Path| {
        p.join("det.onnx").is_file() && p.join("rec.onnx").is_file() && p.join("dict.txt").is_file()
    };
    if let Some(p) = explicit {
        if valid(p) {
            return Ok(p.to_path_buf());
        }
        bail!("OCR models (det.onnx, rec.onnx, dict.txt) not found in {}", p.display());
    }
    if let Ok(env) = std::env::var("RB_OCR_MODELS") {
        let p = PathBuf::from(env);
        if valid(&p) {
            return Ok(p);
        }
    }
    let mut cands = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors() {
            cands.push(anc.join("ocr/models"));
            cands.push(anc.join("models"));
            cands.push(anc.join("feed_app/data/ocr"));
            cands.push(anc.join("data/ocr"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for anc in cwd.ancestors() {
            cands.push(anc.join("ocr/models"));
            cands.push(anc.join("feed_app/data/ocr"));
            cands.push(anc.join("models"));
        }
    }
    for c in cands {
        if valid(&c) {
            return Ok(c);
        }
    }
    bail!("could not locate OCR models (det.onnx, rec.onnx, dict.txt); pass --models DIR or set RB_OCR_MODELS")
}

impl OcrEngine {
    pub fn load(models_dir: Option<&Path>) -> Result<Self> {
        let dir = resolve_models_dir(models_dir)?;
        let det_path = dir.join("det.onnx");
        let rec_path = dir.join("rec.onnx");
        let dict_path = dir.join("dict.txt");

        let det = Model::load_file(&det_path)
            .map_err(|e| anyhow!("load {}: {e}", det_path.display()))?;
        let rec = Model::load_file(&rec_path)
            .map_err(|e| anyhow!("load {}: {e}", rec_path.display()))?;
        let dict_text = std::fs::read_to_string(&dict_path)
            .with_context(|| format!("read {}", dict_path.display()))?;
        let dict: Vec<String> = dict_text
            .lines()
            .map(|l| l.trim_end_matches('\r').to_string())
            .collect();

        Ok(Self {
            det,
            rec,
            dict,
            models_dir: dir,
        })
    }

    pub fn models_dir(&self) -> &Path {
        &self.models_dir
    }

    /// Detects text-line bounding boxes on `rgb` via DBNet.
    /// Returns boxes `(x0, y0, x1, y1, det_score)` in original page pixel coordinates.
    pub fn detect(&self, rgb: &RgbImage) -> Result<Vec<(f32, f32, f32, f32, f32)>> {
        let (orig_w, orig_h) = rgb.dimensions();
        if orig_w == 0 || orig_h == 0 {
            return Ok(Vec::new());
        }

        // Scale down so longest side <= DET_MAX_SIDE, then pad to multiples of 32 with white paper.
        let scale = (DET_MAX_SIDE as f32 / orig_w.max(orig_h) as f32).min(1.0);
        let rw = ((orig_w as f32 * scale).round() as u32).max(32);
        let rh = ((orig_h as f32 * scale).round() as u32).max(32);
        let pad_w = rw.div_ceil(32) * 32;
        let pad_h = rh.div_ceil(32) * 32;

        let resized = if rw == orig_w && rh == orig_h {
            std::borrow::Cow::Borrowed(rgb)
        } else {
            std::borrow::Cow::Owned(image::imageops::resize(rgb, rw, rh, FilterType::Triangle))
        };

        // PaddleOCR DBNet input: NCHW [1, 3, pad_h, pad_w], BGR normalized with ImageNet mean/std.
        const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
        const STD: [f32; 3] = [0.229, 0.224, 0.225];
        let plane = (pad_w * pad_h) as usize;
        // White paper normalized values for right/bottom padding.
        let pad_vals = [
            (1.0 - MEAN[0]) / STD[0],
            (1.0 - MEAN[1]) / STD[1],
            (1.0 - MEAN[2]) / STD[2],
        ];
        let mut data = vec![0.0f32; 3 * plane];
        data[..plane].fill(pad_vals[0]);
        data[plane..2 * plane].fill(pad_vals[1]);
        data[2 * plane..].fill(pad_vals[2]);

        let pw = pad_w as usize;
        for y in 0..rh as usize {
            let row_off = y * pw;
            for x in 0..rw as usize {
                let p = resized.get_pixel(x as u32, y as u32).0;
                let idx = row_off + x;
                // BGR order matching PaddleOCR / OpenCV convention.
                data[idx] = (p[2] as f32 / 255.0 - MEAN[0]) / STD[0];
                data[plane + idx] = (p[1] as f32 / 255.0 - MEAN[1]) / STD[1];
                data[2 * plane + idx] = (p[0] as f32 / 255.0 - MEAN[2]) / STD[2];
            }
        }

        let input = Tensor::from_data(&[1, 3, pad_h as usize, pad_w as usize], data);
        let out_val = self
            .det
            .run_one(input.view().into(), None)
            .map_err(|e| anyhow!("det inference failed: {e}"))?;
        let out: Tensor<f32> = out_val
            .try_into()
            .map_err(|e| anyhow!("det output tensor type error: {e}"))?;

        let shape = out.shape();
        if shape.len() != 4 {
            bail!("unexpected det output shape: {shape:?}");
        }
        let (oh, ow) = (shape[2], shape[3]);
        let prob = out.to_contiguous();
        let pslice: &[f32] = prob.data();

        // Extract connected components above DET_THRESH inside the valid (unpadded) region.
        let valid_w = (rw as usize).min(ow);
        let valid_h = (rh as usize).min(oh);
        let sx = orig_w as f32 / rw as f32;
        let sy = orig_h as f32 / rh as f32;

        let mut visited = vec![false; valid_w * valid_h];
        let mut queue: VecDeque<(usize, usize)> = VecDeque::new();
        let mut boxes: Vec<(f32, f32, f32, f32, f32)> = Vec::new();

        for y in 0..valid_h {
            for x in 0..valid_w {
                let v_idx = y * valid_w + x;
                if visited[v_idx] || pslice[y * ow + x] <= DET_THRESH {
                    continue;
                }
                visited[v_idx] = true;
                queue.push_back((x, y));

                let (mut min_x, mut min_y, mut max_x, mut max_y) = (x, y, x, y);
                let mut sum_p = 0.0f32;
                let mut count = 0usize;

                while let Some((cx, cy)) = queue.pop_front() {
                    let pv = pslice[cy * ow + cx];
                    sum_p += pv;
                    count += 1;
                    min_x = min_x.min(cx);
                    min_y = min_y.min(cy);
                    max_x = max_x.max(cx);
                    max_y = max_y.max(cy);

                    let nbrs = [
                        (cx.wrapping_sub(1), cy),
                        (cx + 1, cy),
                        (cx, cy.wrapping_sub(1)),
                        (cx, cy + 1),
                    ];
                    for (nx, ny) in nbrs {
                        if nx < valid_w && ny < valid_h {
                            let ni = ny * valid_w + nx;
                            if !visited[ni] && pslice[ny * ow + nx] > DET_THRESH {
                                visited[ni] = true;
                                queue.push_back((nx, ny));
                            }
                        }
                    }
                }

                let bw = (max_x - min_x + 1) as f32;
                let bh = (max_y - min_y + 1) as f32;
                if count < 6 || bw < 3.0 || bh < 3.0 {
                    continue;
                }
                let mean_p = sum_p / count as f32;
                if mean_p < DET_BOX_THRESH {
                    continue;
                }

                // DBNet unclip expansion: restores tight shrunk kernel back to full glyph ascenders/descenders.
                let pad_y = (bh * 0.30).max(2.0);
                let pad_x = (bh * 0.32).max(3.0);
                let x0 = ((min_x as f32 - pad_x).max(0.0) * sx).clamp(0.0, orig_w as f32);
                let y0 = ((min_y as f32 - pad_y).max(0.0) * sy).clamp(0.0, orig_h as f32);
                let x1 = (((max_x + 1) as f32 + pad_x).min(valid_w as f32) * sx).clamp(0.0, orig_w as f32);
                let y1 = (((max_y + 1) as f32 + pad_y).min(valid_h as f32) * sy).clamp(0.0, orig_h as f32);

                if x1 - x0 >= 4.0 && y1 - y0 >= 4.0 {
                    boxes.push((x0, y0, x1, y1, mean_p));
                }
            }
        }

        // Top-to-bottom, left-to-right order.
        boxes.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
        Ok(boxes)
    }

    /// Recognizes text for all detected boxes on `rgb` using width-sorted mini-batches.
    pub fn recognize(
        &self,
        rgb: &RgbImage,
        boxes: &[(f32, f32, f32, f32, f32)],
    ) -> Result<Vec<TextLine>> {
        if boxes.is_empty() {
            return Ok(Vec::new());
        }
        let (pw, ph) = rgb.dimensions();

        // Prepare scaled widths and sort indices by target width so batched padding is minimal.
        let mut items: Vec<(usize, u32, u32, u32, u32, u32)> = Vec::with_capacity(boxes.len());
        for (i, &(x0, y0, x1, y1, _)) in boxes.iter().enumerate() {
            let ix0 = (x0.floor().max(0.0) as u32).min(pw.saturating_sub(1));
            let iy0 = (y0.floor().max(0.0) as u32).min(ph.saturating_sub(1));
            let ix1 = (x1.ceil().min(pw as f32) as u32).max(ix0 + 1).min(pw);
            let iy1 = (y1.ceil().min(ph as f32) as u32).max(iy0 + 1).min(ph);
            let cw = ix1 - ix0;
            let ch = iy1 - iy0;
            let tw = (((cw as f32 * REC_HEIGHT as f32) / ch.max(1) as f32).ceil() as u32)
                .clamp(16, REC_MAX_WIDTH);
            items.push((i, ix0, iy0, cw, ch, tw));
        }
        items.sort_by_key(|it| it.5);

        let mut results: Vec<Option<TextLine>> = vec![None; boxes.len()];

        for batch in items.chunks(REC_BATCH) {
            let max_w = batch.iter().map(|it| it.5).max().unwrap_or(16);
            // Round batch width to multiple of 8 for clean SIMD alignment.
            let bw = (max_w.div_ceil(8) * 8) as usize;
            let bh = REC_HEIGHT as usize;
            let bsz = batch.len();
            let plane = bh * bw;
            // Zero-padded on the right (standard PaddleOCR rec padding after [-1, 1] normalization).
            let mut tensor_data = vec![0.0f32; bsz * 3 * plane];

            for (bi, &(_, ix0, iy0, cw, ch, tw)) in batch.iter().enumerate() {
                let crop = image::imageops::crop_imm(rgb, ix0, iy0, cw, ch).to_image();
                let resized = image::imageops::resize(&crop, tw, REC_HEIGHT, FilterType::Triangle);
                let base = bi * 3 * plane;
                let tw_us = tw as usize;
                for y in 0..bh {
                    let row = y * bw;
                    for x in 0..tw_us {
                        let p = resized.get_pixel(x as u32, y as u32).0;
                        let idx = row + x;
                        // BGR normalized to [-1, 1]
                        tensor_data[base + idx] = (p[2] as f32 / 255.0 - 0.5) * 2.0;
                        tensor_data[base + plane + idx] = (p[1] as f32 / 255.0 - 0.5) * 2.0;
                        tensor_data[base + 2 * plane + idx] = (p[0] as f32 / 255.0 - 0.5) * 2.0;
                    }
                }
            }

            let input = Tensor::from_data(&[bsz, 3, bh, bw], tensor_data);
            let out_val = self
                .rec
                .run_one(input.view().into(), None)
                .map_err(|e| anyhow!("rec inference failed: {e}"))?;
            let out: Tensor<f32> = out_val
                .try_into()
                .map_err(|e| anyhow!("rec output tensor type error: {e}"))?;

            let shape = out.shape();
            if shape.len() != 3 {
                bail!("unexpected rec output shape: {shape:?}");
            }
            let (steps, classes) = (shape[1], shape[2]);
            let contig = out.to_contiguous();
            let raw: &[f32] = contig.data();

            for (bi, &(orig_idx, _, _, _, _, tw)) in batch.iter().enumerate() {
                // Only decode time steps corresponding to the unpadded width of this item.
                let valid_steps = ((steps as f32) * (tw as f32 / bw as f32)).ceil() as usize;
                let valid_steps = valid_steps.clamp(1, steps);
                let item_slice = &raw[bi * steps * classes..(bi + 1) * steps * classes];
                let (text, conf, steps_at) = self.ctc_decode(item_slice, valid_steps, classes);
                let (x0, y0, x1, y1, det_score) = boxes[orig_idx];
                // a time step covers bw/steps px of the resized line, cw/tw px of the page
                let (ix0, cw) = (batch[bi].1 as f32, batch[bi].3 as f32);
                let k = (bw as f32 / steps as f32) * (cw / tw as f32);
                let xs = steps_at.iter().map(|&t| ix0 + (t as f32 + 0.5) * k).collect();
                results[orig_idx] = Some(TextLine {
                    x0,
                    y0,
                    x1,
                    y1,
                    text,
                    conf,
                    det_score,
                    xs,
                });
            }
        }

        Ok(results.into_iter().flatten().collect())
    }

    /// The text, its mean confidence, and the time step each of its chars was read at.
    fn ctc_decode(&self, data: &[f32], steps: usize, classes: usize) -> (String, f32, Vec<usize>) {
        let mut chars: Vec<(char, usize)> = Vec::new();
        let mut conf_sum = 0.0f32;
        let mut conf_n = 0usize;
        let mut prev_idx = 0usize;

        for t in 0..steps {
            let row = &data[t * classes..(t + 1) * classes];
            let mut best_i = 0usize;
            let mut best_v = f32::NEG_INFINITY;
            for (c, &v) in row.iter().enumerate() {
                if v > best_v {
                    best_v = v;
                    best_i = c;
                }
            }
            if best_i != 0 && best_i != prev_idx {
                // Handle both already-softmaxed probabilities (0..=1) and raw logits.
                let prob = if best_v >= 0.0 && best_v <= 1.0001 {
                    let row_sum: f32 = row.iter().take(8).sum();
                    if row_sum <= 1.05 && row.iter().all(|&x| x >= -0.001 && x <= 1.001) {
                        best_v.clamp(0.0, 1.0)
                    } else {
                        softmax_at(row, best_v)
                    }
                } else {
                    softmax_at(row, best_v)
                };
                if best_i <= self.dict.len() {
                    chars.extend(self.dict[best_i - 1].chars().map(|c| (c, t)));
                } else {
                    chars.push((' ', t));
                }
                conf_sum += prob;
                conf_n += 1;
            }
            prev_idx = best_i;
        }

        let a = chars.iter().position(|(c, _)| !c.is_whitespace()).unwrap_or(chars.len());
        let b = chars.iter().rposition(|(c, _)| !c.is_whitespace()).map_or(a, |i| i + 1);
        let chars = &chars[a..b.max(a)];
        let conf = if conf_n > 0 { conf_sum / conf_n as f32 } else { 0.0 };
        (chars.iter().map(|c| c.0).collect(), conf, chars.iter().map(|c| c.1).collect())
    }
}

fn softmax_at(row: &[f32], max_v: f32) -> f32 {
    let sum: f32 = row.iter().map(|&v| (v - max_v).exp()).sum();
    if sum > 0.0 { 1.0 / sum } else { 0.0 }
}
