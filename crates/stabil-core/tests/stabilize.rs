//! Kette von der Bewegungsmessung bis zur Korrektur an künstlichen Bildern mit bekannter Bewegung.

use stabil_core::{Config, Correction, Mode, Stabilizer};

const W: usize = 480;
const H: usize = 270;

/// Unregelmäßiges, an jeder Stelle berechenbares Muster.
fn texture(x: f64, y: f64) -> f64 {
    let n = |ix: i64, iy: i64| {
        let mut h = (ix.wrapping_mul(374761393) ^ iy.wrapping_mul(668265263)) as u64;
        h = (h ^ (h >> 13)).wrapping_mul(1274126177);
        ((h ^ (h >> 16)) & 255) as f64
    };
    let (gx, gy) = (x / 9.0, y / 9.0);
    let (ix, iy) = (gx.floor(), gy.floor());
    let s = |t: f64| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (s(gx - ix), s(gy - iy));
    let (ix, iy) = (ix as i64, iy as i64);
    let top = n(ix, iy) * (1.0 - fx) + n(ix + 1, iy) * fx;
    let bottom = n(ix, iy + 1) * (1.0 - fx) + n(ix + 1, iy + 1) * fx;
    top * (1.0 - fy) + bottom * fy
}

/// Kameralage: Verschiebung und Drehung um die Bildmitte.
fn shake(k: usize) -> (f64, f64, f64) {
    let t = k as f64 / 30.0;
    let w = std::f64::consts::TAU;
    (
        5.0 * (w * 0.95 * t).sin() + 1.2 * (w * 5.3 * t).sin(),
        4.0 * (w * 1.9 * t).sin() + 1.0 * (w * 6.1 * t).cos(),
        (0.6 * (w * 0.95 * t + 1.0).sin()).to_radians(),
    )
}

fn to_world(k: usize, x: f64, y: f64) -> (f64, f64) {
    let (dx, dy, r) = shake(k);
    let (s, c) = r.sin_cos();
    let (u, v) = (x - W as f64 / 2.0, y - H as f64 / 2.0);
    (c * u - s * v + dx + 1000.0, s * u + c * v + dy + 1000.0)
}

fn frame(k: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(W * H);
    for y in 0..H {
        for x in 0..W {
            // Fremdes Objekt auf gut einem Fünftel der Fläche, läuft quer durchs Bild
            let ox = 40.0 + 3.0 * k as f64 % 300.0;
            let v = if (x as f64) > ox && (x as f64) < ox + 130.0 && y > 60 {
                texture(x as f64 - ox + 5000.0, y as f64)
            } else {
                let (wx, wy) = to_world(k, x as f64 + 0.5, y as f64 + 0.5);
                texture(wx, wy)
            };
            out.push(v as u8);
        }
    }
    out
}

/// Beschleunigung eines Weltpunkts in der Ausgabe, quadratisch gemittelt.
fn roughness(corrections: &[Correction], from: usize) -> f64 {
    // Welcher Weltpunkt liegt in der Mitte der Ausgabe? Er soll sich gleichmäßig bewegen.
    let centers: Vec<(f64, f64)> = corrections
        .iter()
        .enumerate()
        .map(|(k, c)| {
            let [x, y] = c.map(W as f64 / 2.0, H as f64 / 2.0);
            to_world(k, x, y)
        })
        .collect();
    let a: Vec<f64> = centers[from..]
        .windows(3)
        .map(|w| (w[0].0 - 2.0 * w[1].0 + w[2].0).powi(2) + (w[0].1 - 2.0 * w[1].1 + w[2].1).powi(2))
        .collect();
    (a.iter().sum::<f64>() / a.len() as f64).sqrt()
}

#[test]
fn removes_shake_and_ignores_passers_by() {
    let cfg = Config { mode: Mode::Environment, ..Config::new(W, H, 30.0) };
    let mut s = Stabilizer::new(cfg);
    let n = 150;
    let mut out: Vec<Correction> = (0..n).filter_map(|k| s.push(&frame(k))).collect();
    while let Some(c) = s.finish() {
        out.push(c);
    }
    assert_eq!(out.len(), n);
    let raw = roughness(&vec![Correction::neutral(W, H, cfg.crop); n], 30);
    let stable = roughness(&out, 30);
    println!("Beschleunigung: {raw:.3} -> {stable:.3} Pixel je Bild²");
    assert!(stable < 0.12 * raw, "nur von {raw:.3} auf {stable:.3} beruhigt");
}

/// 30 Bilder pro Sekunde in einer Umgebung mit 60: Jedes Bild kommt doppelt.
#[test]
fn copes_with_doubled_frames() {
    let cfg = Config { mode: Mode::Environment, ..Config::new(W, H, 60.0) };
    let mut s = Stabilizer::new(cfg);
    let mut out = Vec::new();
    for k in 0..240 {
        out.extend(s.push(&frame(k / 2)));
    }
    let every_second: Vec<Correction> = out.iter().step_by(2).copied().collect();
    let raw = roughness(&vec![Correction::neutral(W, H, cfg.crop); every_second.len()], 30);
    let stable = roughness(&every_second, 30);
    assert!(stable < 0.2 * raw, "nur von {raw:.3} auf {stable:.3} beruhigt");
}
