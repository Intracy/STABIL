//! Gesichtserkennung mit YuNet (OpenCV Zoo, MIT-Lizenz), ausgeführt in reinem Rust.

use crate::track::Rect;
use tract_onnx::prelude::*;

static MODEL: &[u8] = include_bytes!("../models/yunet_2023mar.onnx");
const MIN_SCORE: f32 = 0.7;

pub struct Detector {
    model: std::sync::Arc<TypedRunnableModel>,
    w: usize,
    h: usize,
}

impl Detector {
    /// `w`, `h`: Größe des Analysebildes. Erkannt wird auf höchstens 320 Pixeln Kantenlänge.
    pub fn new(w: usize, h: usize) -> TractResult<Self> {
        let k = 320.0 / w.max(h) as f32;
        let round = |v: usize| ((v as f32 * k / 32.0).ceil() as usize * 32).max(64);
        let (w, h) = (round(w), round(h));
        // Die Datei nennt feste Maße für 640 x 640. Ohne sie passt das Netz auf jede Größe.
        let model = tract_onnx::onnx()
            .with_ignore_value_info(true)
            .with_ignore_output_shapes(true)
            .model_for_read(&mut std::io::Cursor::new(MODEL))?
            .with_input_fact(0, f32::fact([1, 3, h, w]).into())?
            .into_optimized()?
            .into_runnable()?;
        Ok(Self { model, w, h })
    }

    /// Sucht Gesichter im Graubild. Ergebnis in Pixeln des Graubildes, bestes zuerst.
    pub fn detect(&self, luma: &[u8], lw: usize, lh: usize) -> TractResult<Vec<Rect>> {
        // Seitenverhältnis erhalten, Rest bleibt schwarz
        let k = (self.w as f32 / lw as f32).min(self.h as f32 / lh as f32);
        let (nw, nh) = ((lw as f32 * k) as usize, (lh as f32 * k) as usize);
        let mut input = vec![0.0f32; 3 * self.w * self.h];
        for y in 0..nh {
            let sy = ((y as f32 + 0.5) / k - 0.5).clamp(0.0, lh as f32 - 1.001);
            let (y0, fy) = (sy as usize, sy.fract());
            for x in 0..nw {
                let sx = ((x as f32 + 0.5) / k - 0.5).clamp(0.0, lw as f32 - 1.001);
                let (x0, fx) = (sx as usize, sx.fract());
                let p = |dx: usize, dy: usize| luma[(y0 + dy) * lw + x0 + dx] as f32;
                input[y * self.w + x] =
                    (p(0, 0) * (1.0 - fx) + p(1, 0) * fx) * (1.0 - fy) + (p(0, 1) * (1.0 - fx) + p(1, 1) * fx) * fy;
            }
        }
        let plane = self.w * self.h;
        input.copy_within(0..plane, plane);
        input.copy_within(0..plane, 2 * plane);
        let tensor = Tensor::from_shape(&[1, 3, self.h, self.w], &input)?;
        let out = self.model.run(tvec!(tensor.into()))?;

        let mut found: Vec<(f32, Rect)> = Vec::new();
        for (level, stride) in [8usize, 16, 32].into_iter().enumerate() {
            // Reihenfolge im Modell: 3x Klasse, 3x Objekt, 3x Rahmen, 3x Gesichtspunkte
            let cls = out[level].to_plain_array_view::<f32>()?;
            let obj = out[level + 3].to_plain_array_view::<f32>()?;
            let bbox = out[level + 6].to_plain_array_view::<f32>()?;
            let (cols, rows) = (self.w / stride, self.h / stride);
            for i in 0..rows * cols {
                let score = (cls[[0, i, 0]].clamp(0.0, 1.0) * obj[[0, i, 0]].clamp(0.0, 1.0)).sqrt();
                if score < MIN_SCORE {
                    continue;
                }
                let s = stride as f32;
                let cx = ((i % cols) as f32 + bbox[[0, i, 0]]) * s;
                let cy = ((i / cols) as f32 + bbox[[0, i, 1]]) * s;
                let (w, h) = (bbox[[0, i, 2]].exp() * s, bbox[[0, i, 3]].exp() * s);
                found.push((score, Rect { x: (cx - w / 2.0) / k, y: (cy - h / 2.0) / k, w: w / k, h: h / k }));
            }
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut kept: Vec<Rect> = Vec::new();
        for (_, r) in found {
            if kept.iter().all(|k| overlap(k, &r) < 0.3) {
                kept.push(r);
            }
        }
        Ok(kept)
    }
}

/// Schnittfläche geteilt durch Vereinigung.
pub fn overlap(a: &Rect, b: &Rect) -> f32 {
    let w = ((a.x + a.w).min(b.x + b.w) - a.x.max(b.x)).max(0.0);
    let h = ((a.y + a.h).min(b.y + b.h) - a.y.max(b.y)).max(0.0);
    let i = w * h;
    i / (a.w * a.h + b.w * b.h - i).max(1e-6)
}
