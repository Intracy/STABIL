//! Die ruhige virtuelle Kamerafahrt.
//!
//! Für jedes auszugebende Bild wird eine kleine Optimierungsaufgabe über gut eine Sekunde
//! gelöst: wenig Beschleunigung und Ruck, der echten Kamera langfristig folgen, die
//! Beschnittreserve nie überschreiten. Bilder im Puffer sind bekannt, danach wird
//! angenommen, dass die Kamera stehen bleibt.

use crate::motion::Similarity;

const ITERATIONS: usize = 50;

/// Löser für eine einzelne Achse. Alle Achsen teilen sich die Matrizen.
struct Solver {
    n: usize,
    rho: f64,
    /// Inverse von `P + rho * I`, zeilenweise.
    inv: Vec<f64>,
    /// Einfluss der drei zuletzt ausgegebenen Lagen.
    past: Vec<[f64; 3]>,
}

impl Solver {
    fn new(n: usize, fps: f64, cutoff: f64) -> Self {
        let m = n + 3;
        let w = 2.0 * std::f64::consts::PI * cutoff;
        let mut q = vec![0.0; m * m];
        for i in 3..m {
            q[i * m + i] = 1.0;
        }
        let mut add = |coef: &[f64], weight: f64| {
            for r in 0..=m - coef.len() {
                for (i, a) in coef.iter().enumerate() {
                    for (j, b) in coef.iter().enumerate() {
                        q[(r + i) * m + r + j] += weight * a * b;
                    }
                }
            }
        };
        add(&[1.0, -2.0, 1.0], fps.powi(4) / w.powi(4));
        add(&[-1.0, 3.0, -3.0, 1.0], 0.02 * fps.powi(6) / w.powi(6));

        let trace: f64 = (3..m).map(|i| q[i * m + i]).sum();
        let rho = 0.02 * trace / n as f64;
        let mut a = vec![0.0; n * n];
        for i in 0..n {
            for j in 0..n {
                a[i * n + j] = q[(i + 3) * m + j + 3] + if i == j { rho } else { 0.0 };
            }
        }
        let past = (0..n).map(|i| [q[(i + 3) * m], q[(i + 3) * m + 1], q[(i + 3) * m + 2]]).collect();
        Self { n, rho, inv: invert(a, n), past }
    }

    /// `target` und `limit` je Bild des Horizonts; liefert die geplante Lage.
    fn solve(&self, target: &[f64], limit: &[f64], past: [f64; 3], z: &mut [f64], u: &mut [f64]) {
        let n = self.n;
        let q: Vec<f64> =
            (0..n).map(|i| self.past[i][0] * past[0] + self.past[i][1] * past[1] + self.past[i][2] * past[2] - target[i]).collect();
        let mut rhs = vec![0.0; n];
        for _ in 0..ITERATIONS {
            for i in 0..n {
                rhs[i] = self.rho * (z[i] - u[i]) - q[i];
            }
            for i in 0..n {
                let x = dot(&self.inv[i * n..(i + 1) * n], &rhs);
                z[i] = (x + u[i]).clamp(target[i] - limit[i], target[i] + limit[i]);
                u[i] += x - z[i];
            }
        }
    }
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    let mut s = [0.0f64; 8];
    let (ca, cb) = (a.chunks_exact(8), b.chunks_exact(8));
    let tail: f64 = ca.remainder().iter().zip(cb.remainder()).map(|(x, y)| x * y).sum();
    for (x, y) in ca.zip(cb) {
        for i in 0..8 {
            s[i] += x[i] * y[i];
        }
    }
    s.iter().sum::<f64>() + tail
}

/// Inverse einer symmetrisch positiv definiten Matrix (Gauß-Jordan, ohne Pivot nötig).
fn invert(mut a: Vec<f64>, n: usize) -> Vec<f64> {
    let mut inv = vec![0.0; n * n];
    for i in 0..n {
        inv[i * n + i] = 1.0;
    }
    for c in 0..n {
        let p = 1.0 / a[c * n + c];
        for j in 0..n {
            a[c * n + j] *= p;
            inv[c * n + j] *= p;
        }
        for r in 0..n {
            let f = a[r * n + c];
            if r != c && f != 0.0 {
                for j in 0..n {
                    a[r * n + j] -= f * a[c * n + j];
                    inv[r * n + j] -= f * inv[c * n + j];
                }
            }
        }
    }
    inv
}

/// Beschnitt und die daraus folgenden Grenzen.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub w: f64,
    pub h: f64,
    pub crop: f64,
}

impl Frame {
    fn max_rot(&self) -> f64 {
        (self.crop * 12.0).to_radians()
    }
    fn max_zoom(&self) -> f64 {
        self.crop * 0.1
    }
    /// Wie weit der Ausschnitt bei gegebener Drehung und Zoom noch verschoben werden darf.
    pub fn room(&self, rot: f64, zoom: f64) -> (f64, f64) {
        let k = zoom.exp() * (1.0 - self.crop);
        let (s, c) = (rot.sin().abs(), rot.cos().abs());
        let (hw, hh) = (self.w / 2.0, self.h / 2.0);
        ((hw - k * (hw * c + hh * s)).max(0.0), (hh - k * (hw * s + hh * c)).max(0.0))
    }
    /// Letzte Sicherung: Diese Lage zeigt garantiert keinen Rand.
    pub fn clamp(&self, s: Similarity) -> Similarity {
        let rot = s.rot.clamp(-self.max_rot(), self.max_rot());
        let zoom = s.zoom.clamp(-self.max_zoom(), self.max_zoom());
        let (rx, ry) = self.room(rot, zoom);
        Similarity { x: s.x.clamp(-rx, rx), y: s.y.clamp(-ry, ry), rot, zoom }
    }
}

pub struct Planner {
    solver: Solver,
    frame: Frame,
    /// Die drei zuletzt ausgegebenen Lagen (Bild -> Welt).
    past: [Similarity; 3],
    /// Warmstart je Achse, bezogen auf die letzte ausgegebene Lage.
    z: [Vec<f64>; 4],
    u: [Vec<f64>; 4],
    started: bool,
}

impl Planner {
    pub fn new(frame: Frame, fps: f64, lookahead: usize, cutoff: f64) -> Self {
        let n = (fps.round() as usize).max(lookahead + 2 + (fps / 2.0) as usize).clamp(12, 150);
        Self {
            solver: Solver::new(n, fps, cutoff),
            frame,
            past: [Similarity::IDENTITY; 3],
            z: std::array::from_fn(|_| vec![0.0; n]),
            u: std::array::from_fn(|_| vec![0.0; n]),
            started: false,
        }
    }

    /// `known`: echte Kameralagen vom auszugebenden Bild bis zum neuesten Bild im Puffer.
    /// Ergebnis: Abbildung vom Ausgabeausschnitt ins Quellbild (ohne den festen Beschnitt).
    pub fn next(&mut self, known: &[Similarity]) -> Similarity {
        if !self.started {
            self.past = [known[0]; 3];
            self.started = true;
        }
        let n = self.solver.n;
        // Alles relativ zur letzten Ausgabelage: So wächst nichts an, und die Achsen der
        // Beschnittgrenze liegen parallel zum Bild, auch wenn die Kamera gedreht wurde.
        let reference = self.past[2];
        let to_local = reference.inverse();
        let window: Vec<Similarity> = (0..n).map(|i| to_local.then_after(&known[i.min(known.len() - 1)])).collect();
        let past = self.past.map(|p| to_local.then_after(&p));

        let axis = |s: &Similarity, i: usize| [s.x, s.y, s.rot, s.zoom][i];
        let mut plan = |i: usize, limit: &[f64]| {
            let target: Vec<f64> = window.iter().map(|s| axis(s, i)).collect();
            let before = [axis(&past[0], i), axis(&past[1], i), axis(&past[2], i)];
            self.solver.solve(&target, limit, before, &mut self.z[i], &mut self.u[i]);
        };
        plan(2, &vec![self.frame.max_rot(); n]);
        plan(3, &vec![self.frame.max_zoom(); n]);
        let (mut lx, mut ly) = (Vec::with_capacity(n), Vec::with_capacity(n));
        for i in 0..n {
            let (x, y) = self.frame.room(self.z[2][i] - window[i].rot, self.z[3][i] - window[i].zoom);
            lx.push(x);
            ly.push(y);
        }
        let mut plan = |i: usize, limit: &[f64]| {
            let target: Vec<f64> = window.iter().map(|s| axis(s, i)).collect();
            let before = [axis(&past[0], i), axis(&past[1], i), axis(&past[2], i)];
            self.solver.solve(&target, limit, before, &mut self.z[i], &mut self.u[i]);
        };
        plan(0, &lx);
        plan(1, &ly);

        let local = Similarity { x: self.z[0][0], y: self.z[1][0], rot: self.z[2][0], zoom: self.z[3][0] };
        let offset = self.frame.clamp(known[0].inverse().then_after(&reference.then_after(&local)));
        let pose = known[0].then_after(&offset);
        self.past = [self.past[1], self.past[2], pose];

        // Warmstart ein Bild weiterschieben und auf die neue Bezugslage umrechnen
        let shift = pose.inverse().then_after(&reference);
        for i in 0..n {
            let j = (i + 1).min(n - 1);
            let p = shift.then_after(&Similarity { x: self.z[0][j], y: self.z[1][j], rot: self.z[2][j], zoom: self.z[3][j] });
            (self.z[0][i], self.z[1][i], self.z[2][i], self.z[3][i]) = (p.x, p.y, p.rot, p.zoom);
            for u in &mut self.u {
                u[i] = if i + 1 < n { u[i + 1] } else { 0.0 };
            }
        }
        offset
    }
}
