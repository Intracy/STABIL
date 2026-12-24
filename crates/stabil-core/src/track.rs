//! Markante Punkte finden und mit pyramidalem Lucas-Kanade ins nächste Bild verfolgen.

use crate::image::{Plane, Pyramid, PAD};

/// Rechteck in Pixeln des Analysebildes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, p: [f32; 2]) -> bool {
        p[0] >= self.x && p[0] < self.x + self.w && p[1] >= self.y && p[1] < self.y + self.h
    }
    pub fn center(&self) -> [f32; 2] {
        [self.x + self.w / 2.0, self.y + self.h / 2.0]
    }
}

/// Ein verfolgter Punkt: Lage im vorigen und im aktuellen Bild.
#[derive(Clone, Copy, Debug)]
pub struct Track {
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub weight: f32,
}

const R: usize = 7; // halbes Suchfenster
const WIN: usize = 2 * R + 1;
const MIN_CORNER: f32 = 40.0;

/// Eckenstärke (kleinerer Eigenwert des Strukturtensors) für das ganze Bild.
pub struct Corners {
    w: usize,
    h: usize,
    score: Vec<f32>,
}

impl Corners {
    pub fn new(p: &Plane) -> Self {
        let (w, h) = (p.w, p.h);
        let n = w * h;
        let (mut xx, mut xy, mut yy) = (vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]);
        for y in 0..h {
            let o = p.offset(0, y);
            let up = &p.px[o - p.stride..o - p.stride + w];
            let dn = &p.px[o + p.stride..o + p.stride + w];
            let lf = &p.px[o - 1..o - 1 + w];
            let rt = &p.px[o + 1..o + 1 + w];
            let r = y * w..(y + 1) * w;
            let (a, b, c) = (&mut xx[r.clone()], &mut xy[r.clone()], &mut yy[r]);
            for x in 0..w {
                let gx = (rt[x] - lf[x]) * 0.5;
                let gy = (dn[x] - up[x]) * 0.5;
                a[x] = gx * gx;
                b[x] = gx * gy;
                c[x] = gy * gy;
            }
        }
        for m in [&mut xx, &mut xy, &mut yy] {
            box5(m, w, h);
        }
        let score = (0..n)
            .map(|i| {
                let (a, b, c) = (xx[i], xy[i], yy[i]);
                0.5 * (a + c - ((a - c) * (a - c) + 4.0 * b * b).sqrt())
            })
            .collect();
        Self { w, h, score }
    }

    /// Sucht in einem Raster aus `gx` x `gy` Zellen je Zelle bis zu `per_cell` Punkte.
    pub fn pick(&self, area: Rect, gx: usize, gy: usize, per_cell: usize, dist: usize, keep: impl Fn([f32; 2]) -> bool, out: &mut Vec<[f32; 2]>) {
        let edge = 5.0;
        let x0 = area.x.max(edge);
        let y0 = area.y.max(edge);
        let x1 = (area.x + area.w).min(self.w as f32 - edge);
        let y1 = (area.y + area.h).min(self.h as f32 - edge);
        if x1 - x0 < 4.0 || y1 - y0 < 4.0 {
            return;
        }
        let cell = |i: usize, n: usize, a: f32, b: f32| (a + (b - a) * i as f32 / n as f32) as usize;
        let mut found: Vec<(usize, usize)> = Vec::with_capacity(per_cell);
        for j in 0..gy {
            for i in 0..gx {
                let (cx0, cx1) = (cell(i, gx, x0, x1), cell(i + 1, gx, x0, x1));
                let (cy0, cy1) = (cell(j, gy, y0, y1), cell(j + 1, gy, y0, y1));
                found.clear();
                for _ in 0..per_cell {
                    let mut best = (MIN_CORNER, usize::MAX, 0);
                    for y in cy0..cy1 {
                        let row = &self.score[y * self.w + cx0..y * self.w + cx1];
                        for (k, &s) in row.iter().enumerate() {
                            if s > best.0 {
                                let x = cx0 + k;
                                let free = found.iter().all(|f| f.0.abs_diff(x) > dist || f.1.abs_diff(y) > dist);
                                if free && keep([x as f32, y as f32]) {
                                    best = (s, x, y);
                                }
                            }
                        }
                    }
                    if best.1 == usize::MAX {
                        break;
                    }
                    found.push((best.1, best.2));
                    out.push([best.1 as f32, best.2 as f32]);
                }
            }
        }
    }
}

fn box5(m: &mut [f32], w: usize, h: usize) {
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        let (s, d) = (&m[y * w..(y + 1) * w], &mut tmp[y * w..(y + 1) * w]);
        for x in 2..w - 2 {
            d[x] = s[x - 2] + s[x - 1] + s[x] + s[x + 1] + s[x + 2];
        }
    }
    for y in 2..h - 2 {
        for x in 0..w {
            let i = y * w + x;
            m[i] = tmp[i - 2 * w] + tmp[i - w] + tmp[i] + tmp[i + w] + tmp[i + 2 * w];
        }
    }
    // Rand ohne vollständiges Fenster nicht verwenden
    for y in 0..h {
        for x in 0..w {
            if y < 2 || y >= h - 2 || x < 2 || x >= w - 2 {
                m[y * w + x] = 0.0;
            }
        }
    }
}

/// Bilinear abgetastetes Fenster der Breite `N` ab der linken oberen Ecke.
#[inline]
fn patch<const N: usize>(p: &Plane, x: f32, y: f32, out: &mut [[f32; N]; N]) {
    let (fx, fy) = (x.floor(), y.floor());
    let (ax, ay) = (x - fx, y - fy);
    let o = ((fy as isize + PAD as isize) * p.stride as isize + fx as isize + PAD as isize) as usize;
    let (w00, w01, w10, w11) = ((1.0 - ax) * (1.0 - ay), ax * (1.0 - ay), (1.0 - ax) * ay, ax * ay);
    for (r, line) in out.iter_mut().enumerate() {
        let a = &p.px[o + r * p.stride..][..N + 1];
        let b = &p.px[o + (r + 1) * p.stride..][..N + 1];
        for i in 0..N {
            line[i] = a[i] * w00 + a[i + 1] * w01 + b[i] * w10 + b[i + 1] * w11;
        }
    }
}

/// Liegt das Fenster samt Rand noch im gepolsterten Bild?
#[inline]
fn fits(p: &Plane, x: f32, y: f32) -> bool {
    let m = (PAD - 2) as f32;
    let r = (R + 1) as f32;
    x - r >= -m && y - r >= -m && x + r + 1.0 <= p.w as f32 + m && y + r + 1.0 <= p.h as f32 + m
}

/// Verfolgt einen Punkt. `None`, wenn er verloren ging oder das Bild verlassen hat.
fn follow(prev: &Pyramid, cur: &Pyramid, pt: [f32; 2], guess: [f32; 2]) -> Option<[f32; 2]> {
    let top = prev.levels.len() - 1;
    let k = (1 << top) as f32;
    let mut d = [guess[0] / k, guess[1] / k];
    let mut tpl = [[0.0f32; WIN + 2]; WIN + 2];
    let mut win = [[0.0f32; WIN]; WIN];
    let mut residual = 0.0;
    for lv in (0..=top).rev() {
        let (a, b) = (&prev.levels[lv], &cur.levels[lv]);
        let s = 1.0 / (1 << lv) as f32;
        // Pixelmitten: Ebene l liegt um einen halben Pixel versetzt
        let p = [(pt[0] + 0.5) * s - 0.5, (pt[1] + 0.5) * s - 0.5];
        if fits(a, p[0], p[1]) {
            let r = R as f32;
            patch(a, p[0] - r - 1.0, p[1] - r - 1.0, &mut tpl);
            let (mut gx, mut gy) = ([[0.0f32; WIN]; WIN], [[0.0f32; WIN]; WIN]);
            let (mut xx, mut xy, mut yy) = (0.0f32, 0.0f32, 0.0f32);
            for j in 0..WIN {
                for i in 0..WIN {
                    let x = (tpl[j + 1][i + 2] - tpl[j + 1][i]) * 0.5;
                    let y = (tpl[j + 2][i + 1] - tpl[j][i + 1]) * 0.5;
                    gx[j][i] = x;
                    gy[j][i] = y;
                    xx += x * x;
                    xy += x * y;
                    yy += y * y;
                }
            }
            let det = xx * yy - xy * xy;
            if det > 1.0 {
                for _ in 0..10 {
                    let q = [p[0] + d[0], p[1] + d[1]];
                    if !fits(b, q[0], q[1]) {
                        if lv == 0 {
                            return None;
                        }
                        break;
                    }
                    patch(b, q[0] - r, q[1] - r, &mut win);
                    let (mut ex, mut ey, mut err) = (0.0f32, 0.0f32, 0.0f32);
                    for j in 0..WIN {
                        let (t, wj, gxj, gyj) = (&tpl[j + 1], &win[j], &gx[j], &gy[j]);
                        let (mut sx, mut sy, mut se) = (0.0f32, 0.0f32, 0.0f32);
                        for i in 0..WIN {
                            let e = t[i + 1] - wj[i];
                            sx += e * gxj[i];
                            sy += e * gyj[i];
                            se += e.abs();
                        }
                        ex += sx;
                        ey += sy;
                        err += se;
                    }
                    residual = err / (WIN * WIN) as f32;
                    let step = [(yy * ex - xy * ey) / det, (xx * ey - xy * ex) / det];
                    d[0] += step[0];
                    d[1] += step[1];
                    if step[0] * step[0] + step[1] * step[1] < 0.0004 {
                        break;
                    }
                }
            } else if lv == 0 {
                return None;
            }
        } else if lv == 0 {
            return None;
        }
        if lv > 0 {
            d = [d[0] * 2.0, d[1] * 2.0];
        }
    }
    let q = [pt[0] + d[0], pt[1] + d[1]];
    let l = &cur.levels[0];
    let inside = q[0] >= 2.0 && q[1] >= 2.0 && q[0] < l.w as f32 - 2.0 && q[1] < l.h as f32 - 2.0;
    (inside && residual < 22.0 && d[0].is_finite() && d[1].is_finite()).then_some(q)
}

pub fn follow_all(prev: &Pyramid, cur: &Pyramid, pts: &[[f32; 2]], guess: [f32; 2], weight: f32, out: &mut Vec<Track>) {
    out.extend(pts.iter().filter_map(|&from| follow(prev, cur, from, guess).map(|to| Track { from, to, weight })));
}
