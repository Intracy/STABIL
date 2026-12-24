//! Die harte Zusage: nie ein schwarzer Rand, egal was die Kamera macht.

use stabil_core::motion::Similarity;
use stabil_core::path::{Frame, Planner};
use stabil_core::{Config, Correction, Mode, Stabilizer};

struct Rng(u64);
impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as f64 / (1u64 << 31) as f64) * 2.0 - 1.0
    }
}

fn corners_inside(o: Similarity, f: Frame) {
    let (hw, hh) = (f.w / 2.0 * (1.0 - f.crop), f.h / 2.0 * (1.0 - f.crop));
    for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        let p = o.apply([sx * hw, sy * hh]);
        assert!(p[0].abs() <= f.w / 2.0 + 1e-6 && p[1].abs() <= f.h / 2.0 + 1e-6, "Rand sichtbar: {o:?} -> {p:?}");
    }
}

#[test]
fn never_shows_an_edge() {
    for seed in 0..40u64 {
        let mut r = Rng(seed * 7919 + 1);
        let frame = Frame { w: 1920.0, h: 1080.0, crop: [0.05, 0.10, 0.12, 0.15][seed as usize % 4] };
        let look = [0, 1, 3, 6][(seed / 4) as usize % 4];
        let mut p = Planner::new(frame, 30.0, look, 0.55);
        let force = 10f64.powf(1.5 + r.unit() * 1.5); // ruhig bis völlig irre
        let mut pose = Similarity::IDENTITY;
        let mut poses = Vec::new();
        for _ in 0..240 {
            let step = Similarity { x: r.unit() * force, y: r.unit() * force, rot: r.unit() * force * 1e-3, zoom: r.unit() * force * 1e-4 };
            pose = pose.then_after(&step);
            poses.push(pose);
        }
        for k in 0..240 {
            let o = p.next(&poses[k..(k + look + 1).min(240)]);
            assert!(o.x.is_finite() && o.y.is_finite() && o.rot.is_finite() && o.zoom.is_finite());
            corners_inside(o, frame);
        }
    }
}

#[test]
fn standing_camera_stays_centered() {
    let frame = Frame { w: 1920.0, h: 1080.0, crop: 0.12 };
    let mut p = Planner::new(frame, 60.0, 6, 0.55);
    for _ in 0..120 {
        let o = p.next(&[Similarity::IDENTITY; 7]);
        assert!(o.x.abs() < 1e-6 && o.y.abs() < 1e-6 && o.rot.abs() < 1e-9);
    }
}

#[test]
fn neutral_correction_covers_the_crop() {
    let c = Correction::neutral(1920, 1080, 0.10);
    let [x, y] = c.map(0.0, 0.0);
    assert!((x - 96.0).abs() < 1e-9 && (y - 54.0).abs() < 1e-9);
    let [x, y] = c.map(1920.0, 1080.0);
    assert!((x - 1824.0).abs() < 1e-9 && (y - 1026.0).abs() < 1e-9);
}

#[test]
fn survives_useless_input() {
    let mut cfg = Config::new(1280, 720, 30.0);
    cfg.mode = Mode::Environment;
    let mut s = Stabilizer::new(cfg);
    let (w, h) = s.analysis_size();
    let mut r = Rng(3);
    let mut out = 0;
    for k in 0..60 {
        let img: Vec<u8> = match k / 15 {
            0 => vec![0; w * h],                                              // schwarz
            1 => (0..w * h).map(|_| (r.unit() * 127.0 + 128.0) as u8).collect(), // Rauschen
            2 => vec![(k * 4) as u8; w * h],                                  // Blende
            _ => vec![255; w * h],
        };
        if let Some(c) = s.push(&img) {
            assert!(c.m.iter().all(|v| v.is_finite()));
            out += 1;
        }
    }
    while s.finish().is_some() {
        out += 1;
    }
    assert_eq!(out, 60, "jedes Bild muss genau eine Korrektur bekommen");
}

#[test]
fn face_detection_loads_for_every_shape() {
    for (w, h) in [(480, 270), (270, 480), (480, 360), (480, 200)] {
        let d = stabil_core::face::Detector::new(w, h).expect("Modell muss laden");
        assert!(d.detect(&vec![90; w * h], w, h).unwrap().is_empty(), "leeres Bild enthält kein Gesicht");
    }
}
