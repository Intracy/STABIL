//! Bildausgabe auf der CPU: verschieben, drehen und skalieren in zwei Durchgängen.
//!
//! Zuerst waagerecht, dann senkrecht, jeweils mit Catmull-Rom. Bei kleinen Drehwinkeln ist
//! das praktisch gleichwertig zur vollen 4x4-Abtastung und deutlich schneller.

use stabil_core::Correction;

/// Eine Ebene eines YUV-Bildes.
#[derive(Clone, Copy)]
struct Plane {
    w: usize,
    h: usize,
    m: [f64; 6],
}

#[inline(always)]
fn cubic(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    p1 + 0.5 * t * (p2 - p0 + t * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + t * (3.0 * (p1 - p2) + p3 - p0)))
}

/// Größe eines yuv420p-Bildes in Bytes.
pub fn frame_len(w: usize, h: usize) -> usize {
    w * h + 2 * (w / 2) * (h / 2)
}

/// Rechnet ein yuv420p-Bild um. `src` und `dst` haben dieselbe Größe.
pub fn warp_yuv420(src: &[u8], dst: &mut [u8], w: usize, h: usize, c: &Correction, threads: usize) {
    let half = |m: [f64; 6]| [m[0], m[1], m[2] / 2.0, m[3], m[4], m[5] / 2.0];
    let (cw, ch) = (w / 2, h / 2);
    let luma = Plane { w, h, m: c.m };
    let chroma = Plane { w: cw, h: ch, m: half(c.m) };
    let (sy, sc) = src.split_at(w * h);
    let (su, sv) = sc.split_at(cw * ch);
    let (dy, dc) = dst.split_at_mut(w * h);
    let (du, dv) = dc.split_at_mut(cw * ch);

    let mut jobs: Vec<(Plane, &[u8], usize, &mut [u8])> = Vec::new();
    let rows = h.div_ceil(threads.max(1));
    for (i, part) in dy.chunks_mut(rows * w).enumerate() {
        jobs.push((luma, sy, i * rows, part));
    }
    std::thread::scope(|s| {
        // Farbebenen nebenher: zusammen halb so viel Arbeit wie die Helligkeit
        let crow = ch.div_ceil(threads.max(1));
        for (i, (pu, pv)) in du.chunks_mut(crow * cw).zip(dv.chunks_mut(crow * cw)).enumerate() {
            let job = jobs.get_mut(i).map(|j| (j.0, j.1, j.2, std::mem::take(&mut j.3)));
            s.spawn(move || {
                if let Some((p, src, y, out)) = job {
                    band(p, src, y, out);
                }
                band(chroma, su, i * crow, pu);
                band(chroma, sv, i * crow, pv);
            });
        }
    });
}

/// Rechnet die Zeilen ab `v0`; `out` legt fest, wie viele.
fn band(p: Plane, src: &[u8], v0: usize, out: &mut [u8]) {
    let Plane { w, h, m: [a, b, c, d, e, f] } = p;
    let rows = out.len() / w;
    let sy = |u: f64, v: f64| d * u + e * v + f - 0.5;
    let (u1, va, vb) = (w as f64 - 0.5, v0 as f64 + 0.5, (v0 + rows) as f64 - 0.5);
    let ends = [sy(0.5, va), sy(u1, va), sy(0.5, vb), sy(u1, vb)];
    let first = ends.iter().cloned().fold(f64::MAX, f64::min).floor() as isize - 1;
    let last = ends.iter().cloned().fold(f64::MIN, f64::max).floor() as isize + 2;

    // Durchgang 1: jede benötigte Quellzeile waagerecht abtasten
    let count = (last - first + 1) as usize;
    let mut mid = vec![0.0f32; count * w];
    let mut line = vec![0.0f32; w + 8];
    let step = a - b * d / e;
    for (i, row) in mid.chunks_exact_mut(w).enumerate() {
        let y = first + i as isize;
        let s = &src[y.clamp(0, h as isize - 1) as usize * w..][..w];
        line[..4].fill(s[0] as f32);
        line[w + 4..].fill(s[w - 1] as f32);
        for (l, v) in line[4..w + 4].iter_mut().zip(s) {
            *l = *v as f32;
        }
        // +4 wegen des Randes der Zeile, Festkomma mit 32 Nachkommabits gegen Drift
        let start = step * 0.5 + b * (y as f64 + 0.5 - f) / e + c - 0.5 + 4.0;
        let fixed = |v: f64| (v * 4294967296.0) as i64;
        let (mut x, dx) = (fixed(start.max(1.0)), fixed(step));
        let top = w + 4;
        for q in row.iter_mut() {
            let k = ((x >> 32) as usize).clamp(1, top);
            let t = (x as u32) as f32 * (1.0 / 4294967296.0);
            let n: &[f32; 4] = line[k - 1..k + 3].try_into().unwrap();
            *q = cubic(n[0], n[1], n[2], n[3], t);
            x += dx;
        }
    }

    // Durchgang 2: senkrecht, abschnittsweise, solange dieselben vier Zeilen gelten
    for (r, dst) in out.chunks_exact_mut(w).enumerate() {
        let base = sy(0.5, (v0 + r) as f64 + 0.5) - first as f64;
        let mut u = 0;
        while u < w {
            let y = (base + d * u as f64).floor();
            let end = if d.abs() < 1e-9 {
                w
            } else {
                let edge = if d > 0.0 { y + 1.0 } else { y };
                (((edge - base) / d).ceil() as usize).clamp(u + 1, w)
            };
            let k = (y as isize).clamp(1, count as isize - 3) as usize;
            let part = |i: usize| &mid[(k + i - 1) * w + u..(k + i - 1) * w + end];
            let (p0, p1, p2, p3) = (part(0), part(1), part(2), part(3));
            let (t0, dt) = ((base + d * u as f64 - y) as f32, d as f32);
            for (i, o) in dst[u..end].iter_mut().enumerate() {
                let t = t0 + dt * i as f32;
                let v = cubic(p0[i], p1[i], p2[i], p3[i], t) + 0.5;
                // SAFETY: Der Wert liegt nach clamp sicher im Bereich von u8.
                *o = unsafe { v.clamp(0.0, 255.0).to_int_unchecked::<i32>() } as u8;
            }
            u = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_keeps_the_picture() {
        let (w, h) = (64, 48);
        let src: Vec<u8> = (0..frame_len(w, h)).map(|i| (i * 37 % 251) as u8).collect();
        let mut dst = vec![0; src.len()];
        warp_yuv420(&src, &mut dst, w, h, &Correction { m: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0] }, 3);
        assert_eq!(src, dst);
    }

    /// Vergleich mit einer weichen Funktion, die sich an jeder Stelle exakt berechnen lässt.
    #[test]
    fn matches_the_exact_position() {
        let (w, h) = (640usize, 360usize);
        let f = |x: f64, y: f64| 128.0 + 60.0 * (x * 0.05).sin() + 50.0 * (y * 0.07).cos();
        let mut src = vec![128u8; frame_len(w, h)];
        for y in 0..h {
            for x in 0..w {
                src[y * w + x] = f(x as f64 + 0.5, y as f64 + 0.5).round() as u8;
            }
        }
        for (rot, dx, dy) in [(0.0f64, 3.3, -2.7), (1.4, 5.0, 4.0), (-1.4, -8.2, 1.1)] {
            let (s, c) = rot.to_radians().sin_cos();
            let k = 0.88;
            let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
            let m = [k * c, -k * s, cx + dx - k * c * cx + k * s * cy, k * s, k * c, cy + dy - k * s * cx - k * c * cy];
            let corr = Correction { m };
            let mut dst = vec![0; src.len()];
            warp_yuv420(&src, &mut dst, w, h, &corr, 4);
            for y in 0..h {
                for x in 0..w {
                    let [sx, sy] = corr.map(x as f64 + 0.5, y as f64 + 0.5);
                    let want = f(sx, sy);
                    let got = dst[y * w + x] as f64;
                    assert!((want - got).abs() < 2.0, "Drehung {rot}: ({x},{y}) {got} statt {want}");
                }
            }
        }
    }

    /// Tempo messen: `cargo test --release -p stabil -- --ignored --nocapture tempo`
    #[test]
    #[ignore]
    fn tempo() {
        let (w, h) = (1920, 1080);
        let src: Vec<u8> = (0..frame_len(w, h)).map(|i| (i * 7 % 256) as u8).collect();
        let mut dst = vec![0; src.len()];
        let (s, c) = 1f64.to_radians().sin_cos();
        let m = Correction { m: [0.88 * c, -0.88 * s, 120.0, 0.88 * s, 0.88 * c, 40.0] };
        for threads in [1, 2, 4] {
            let t = std::time::Instant::now();
            for _ in 0..50 {
                warp_yuv420(&src, &mut dst, w, h, &m, threads);
            }
            println!("{threads} Threads: {:.1} ms je Bild", t.elapsed().as_secs_f64() * 20.0);
        }
    }
}
