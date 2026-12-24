//! Gemeinsame Bewegung aus vielen Punktbewegungen: Verschiebung, Drehung, Zoom.

use crate::track::Track;

/// Ähnlichkeitsabbildung `y = e^zoom * R(rot) * x + (x, y)`.
///
/// Koordinaten sind auf die Bildmitte bezogen. Dieselbe Form dient als Bewegung zwischen
/// zwei Bildern und als Kameralage (Bild -> Welt).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Similarity {
    pub x: f64,
    pub y: f64,
    pub rot: f64,
    pub zoom: f64,
}

impl Similarity {
    pub const IDENTITY: Self = Self { x: 0.0, y: 0.0, rot: 0.0, zoom: 0.0 };

    pub fn apply(&self, p: [f64; 2]) -> [f64; 2] {
        let (s, c) = self.rot.sin_cos();
        let k = self.zoom.exp();
        [k * (c * p[0] - s * p[1]) + self.x, k * (s * p[0] + c * p[1]) + self.y]
    }

    /// Erst `other`, dann `self`.
    pub fn then_after(&self, other: &Self) -> Self {
        let [x, y] = self.apply([other.x, other.y]);
        Self { x, y, rot: self.rot + other.rot, zoom: self.zoom + other.zoom }
    }

    pub fn inverse(&self) -> Self {
        let inv = Self { x: 0.0, y: 0.0, rot: -self.rot, zoom: -self.zoom };
        let [x, y] = inv.apply([-self.x, -self.y]);
        Self { x, y, ..inv }
    }

    pub fn mix(&self, other: &Self, w: f64) -> Self {
        let f = |a: f64, b: f64| a + (b - a) * w;
        Self { x: f(self.x, other.x), y: f(self.y, other.y), rot: f(self.rot, other.rot), zoom: f(self.zoom, other.zoom) }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Fit {
    pub motion: Similarity,
    pub inliers: usize,
    /// Anteil der Punkte, die zur gemeinsamen Bewegung passen (0 bis 1).
    pub share: f32,
}

/// Kleiner deterministischer Zufallsgenerator: gleiche Eingabe, gleiches Ergebnis.
struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// Lineare Form `x' = a*x - b*y + tx`, `y' = b*x + a*y + ty`.
#[derive(Clone, Copy)]
struct Lin {
    a: f32,
    b: f32,
    tx: f32,
    ty: f32,
}

impl Lin {
    #[inline]
    fn err2(&self, t: &Track) -> f32 {
        let dx = self.a * t.from[0] - self.b * t.from[1] + self.tx - t.to[0];
        let dy = self.b * t.from[0] + self.a * t.from[1] + self.ty - t.to[1];
        dx * dx + dy * dy
    }

    fn least_squares(tracks: &[Track], keep: impl Fn(&Track) -> f32) -> Option<Self> {
        let (mut n, mut fx, mut fy, mut tx, mut ty) = (0.0f64, 0.0, 0.0, 0.0, 0.0);
        for t in tracks {
            let w = keep(t) as f64;
            n += w;
            fx += w * t.from[0] as f64;
            fy += w * t.from[1] as f64;
            tx += w * t.to[0] as f64;
            ty += w * t.to[1] as f64;
        }
        if n < 2.0 {
            return None;
        }
        let (fx, fy, tx, ty) = (fx / n, fy / n, tx / n, ty / n);
        let (mut p, mut q, mut v) = (0.0f64, 0.0, 0.0);
        for t in tracks {
            let w = keep(t) as f64;
            let (x, y) = (t.from[0] as f64 - fx, t.from[1] as f64 - fy);
            let (u, r) = (t.to[0] as f64 - tx, t.to[1] as f64 - ty);
            p += w * (x * u + y * r);
            q += w * (x * r - y * u);
            v += w * (x * x + y * y);
        }
        if v < 1.0 {
            return None;
        }
        let (a, b) = (p / v, q / v);
        Some(Self { a: a as f32, b: b as f32, tx: (tx - a * fx + b * fy) as f32, ty: (ty - b * fx - a * fy) as f32 })
    }
}

/// Bestimmt die gemeinsame Bewegung per RANSAC und verfeinert sie mit allen passenden Punkten.
///
/// `center` ist der Bezugspunkt, auf den sich das Ergebnis bezieht (Bildmitte).
pub fn fit(tracks: &[Track], center: [f32; 2], tolerance: f32, min_inliers: usize) -> Option<Fit> {
    let n = tracks.len();
    if n < min_inliers.max(3) {
        return None;
    }
    // Auf die Bildmitte beziehen, das hält die Rechnung numerisch ruhig
    let local: Vec<Track> = tracks
        .iter()
        .map(|t| Track {
            from: [t.from[0] - center[0], t.from[1] - center[1]],
            to: [t.to[0] - center[0], t.to[1] - center[1]],
            weight: t.weight,
        })
        .collect();
    let limit = tolerance * tolerance;
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut best: Option<(f32, Lin)> = None;
    for _ in 0..160 {
        let (i, j) = (rng.below(n), rng.below(n));
        let (p, q) = (&local[i], &local[j]);
        let (dx, dy) = (q.from[0] - p.from[0], q.from[1] - p.from[1]);
        let v = dx * dx + dy * dy;
        if v < 64.0 {
            continue;
        }
        let (du, dv) = (q.to[0] - p.to[0], q.to[1] - p.to[1]);
        let (a, b) = ((dx * du + dy * dv) / v, (dx * dv - dy * du) / v);
        let m = Lin { a, b, tx: p.to[0] - a * p.from[0] + b * p.from[1], ty: p.to[1] - b * p.from[0] - a * p.from[1] };
        // Weiche Zählung: gut passende Punkte zählen mehr als gerade noch passende
        let score: f32 = local.iter().map(|t| t.weight * (1.0 - m.err2(t) / limit).max(0.0)).sum();
        if best.is_none_or(|b| score > b.0) {
            best = Some((score, m));
        }
    }
    let mut m = best?.1;
    for _ in 0..3 {
        m = Lin::least_squares(&local, |t| {
            let r = (1.0 - m.err2(t) / limit).max(0.0);
            t.weight * r * r
        })?;
    }
    let inliers = local.iter().filter(|t| m.err2(t) < limit).count();
    let zoom = (m.a.hypot(m.b) as f64).ln();
    let rot = (m.b as f64).atan2(m.a as f64);
    let plausible = zoom.abs() < 0.2 && rot.abs() < 0.2;
    (inliers >= min_inliers && plausible).then(|| Fit {
        motion: Similarity { x: m.tx as f64, y: m.ty as f64, rot, zoom },
        inliers,
        share: inliers as f32 / n as f32,
    })
}
