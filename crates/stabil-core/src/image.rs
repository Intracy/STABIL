//! Kleine Graubilder mit Rand und die Bildpyramide für die Punktverfolgung.

/// Rand um jede Ebene. Muss größer sein als das halbe Suchfenster plus Reserve.
pub const PAD: usize = 12;
pub const LEVELS: usize = 4;

/// Graubild mit repliziertem Rand, damit Suchfenster am Bildrand nicht herausfallen.
#[derive(Clone)]
pub struct Plane {
    pub w: usize,
    pub h: usize,
    pub stride: usize,
    pub px: Vec<f32>,
}

impl Plane {
    fn empty(w: usize, h: usize) -> Self {
        let stride = w + 2 * PAD;
        Self { w, h, stride, px: vec![0.0; stride * (h + 2 * PAD)] }
    }

    fn from_luma(luma: &[u8], w: usize, h: usize) -> Self {
        let mut p = Self::empty(w, h);
        for y in 0..h {
            let o = p.offset(0, y);
            for (d, s) in p.px[o..o + w].iter_mut().zip(&luma[y * w..(y + 1) * w]) {
                *d = *s as f32;
            }
        }
        p.replicate_border();
        p
    }

    #[inline]
    pub fn offset(&self, x: usize, y: usize) -> usize {
        (y + PAD) * self.stride + x + PAD
    }

    fn replicate_border(&mut self) {
        for y in PAD..PAD + self.h {
            let row = &mut self.px[y * self.stride..(y + 1) * self.stride];
            let (l, r) = (row[PAD], row[PAD + self.w - 1]);
            row[..PAD].fill(l);
            row[PAD + self.w..].fill(r);
        }
        let s = self.stride;
        for y in 0..PAD {
            self.px.copy_within(PAD * s..(PAD + 1) * s, y * s);
            let last = PAD + self.h - 1;
            self.px.copy_within(last * s..(last + 1) * s, (last + 1 + y) * s);
        }
    }

    /// Halbiert mit dem Filter 1-3-3-1.
    fn half(&self) -> Self {
        let (w, h) = (self.w / 2, self.h / 2);
        let mut out = Self::empty(w, h);
        let mut row = vec![0.0f32; self.stride];
        for y in 0..h {
            let o = self.offset(0, 2 * y) - PAD;
            let s = self.stride;
            let (a, b, c, d) = (
                &self.px[o - s..o],
                &self.px[o..o + s],
                &self.px[o + s..o + 2 * s],
                &self.px[o + 2 * s..o + 3 * s],
            );
            for i in 0..s {
                row[i] = (a[i] + d[i] + 3.0 * (b[i] + c[i])) * (1.0 / 64.0);
            }
            let q = out.offset(0, y);
            for x in 0..w {
                let i = PAD + 2 * x;
                out.px[q + x] = row[i - 1] + row[i + 2] + 3.0 * (row[i] + row[i + 1]);
            }
        }
        out.replicate_border();
        out
    }
}

pub struct Pyramid {
    pub levels: Vec<Plane>,
}

impl Pyramid {
    pub fn new(luma: &[u8], w: usize, h: usize) -> Self {
        let mut levels = vec![Plane::from_luma(luma, w, h)];
        while levels.len() < LEVELS {
            let last = levels.last().unwrap();
            if last.w < 48 || last.h < 48 {
                break;
            }
            let next = last.half();
            levels.push(next);
        }
        Self { levels }
    }
}

/// Mittlerer Betrag der Differenz, zum Erkennen doppelter Bilder.
pub fn mean_abs_diff(a: &[u8], b: &[u8]) -> f32 {
    let sum: u64 = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u64).sum();
    sum as f32 / a.len().max(1) as f32
}

/// Verkleinert eine Helligkeitsebene durch Flächenmittelung auf `dw` x `dh`.
pub fn downscale(src: &[u8], sw: usize, sh: usize, stride: usize, dw: usize, dh: usize, out: &mut Vec<u8>) {
    out.clear();
    out.reserve(dw * dh);
    if dw >= sw || dh >= sh {
        for y in 0..dh {
            for x in 0..dw {
                out.push(src[(y * sh / dh) * stride + x * sw / dw]);
            }
        }
        return;
    }
    let mut acc = vec![0u16; sw];
    // Höchstens 8 Zeilen je Zielzeile mitteln, das reicht gegen Flimmern und hält 4K schnell.
    for y in 0..dh {
        let (y0, y1) = (y * sh / dh, ((y + 1) * sh / dh).max(y * sh / dh + 1));
        let step = (y1 - y0).div_ceil(8);
        acc.fill(0);
        let mut rows = 0u32;
        for sy in (y0..y1).step_by(step) {
            for (a, s) in acc.iter_mut().zip(&src[sy * stride..sy * stride + sw]) {
                *a += *s as u16;
            }
            rows += 1;
        }
        for x in 0..dw {
            let (x0, x1) = (x * sw / dw, ((x + 1) * sw / dw).max(x * sw / dw + 1));
            let sum: u32 = acc[x0..x1].iter().map(|v| *v as u32).sum();
            out.push((sum / (rows * (x1 - x0) as u32)) as u8);
        }
    }
}

/// Größe des Analysebildes: lange Seite 480, Seitenverhältnis bleibt.
pub fn analysis_size(w: usize, h: usize) -> (usize, usize) {
    const LONG: f32 = 480.0;
    let k = (LONG / w.max(h) as f32).min(1.0);
    let f = |v: usize| (((v as f32 * k) / 2.0).round() as usize * 2).max(64);
    (f(w), f(h))
}
