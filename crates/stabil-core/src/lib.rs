//! Rechenkern von STABIL.
//!
//! Der Kern bekommt kleine Graubilder und liefert je Bild eine Korrektur. Er kennt weder
//! Dateien noch Netzwerk noch GPU, deshalb nutzen ihn OBS-Plugin und Server gemeinsam.

pub mod face;
pub mod image;
pub mod motion;
pub mod path;
pub mod subject;
pub mod track;

use image::Pyramid;
use motion::Similarity;
use path::{Frame, Planner};
use std::collections::VecDeque;
use subject::Subject;
use track::{Corners, Rect, Track};

/// Was im Bild ruhig stehen soll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Umgebung, bei Selfies automatisch die Person.
    Auto,
    Environment,
    /// Person, sobald ein Gesicht zu sehen ist, auch ein kleines.
    Person,
}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub width: usize,
    pub height: usize,
    pub fps: f64,
    /// Beschnitt insgesamt, 0.12 heißt: 88 % des Bildes bleiben.
    pub crop: f64,
    /// Vorausschau in Bildern.
    pub lookahead: usize,
    /// 0 = kaum, 1 = sehr stark.
    pub strength: f64,
    pub mode: Mode,
    /// Gesichtserkennung im eigenen Thread. Für Livebetrieb an, für Dateien aus.
    pub threaded: bool,
}

impl Config {
    pub fn new(width: usize, height: usize, fps: f64) -> Self {
        Self { width, height, fps, crop: 0.12, lookahead: lookahead_frames(100.0, fps), strength: 0.65, mode: Mode::Auto, threaded: true }
    }
}

pub fn lookahead_frames(ms: f64, fps: f64) -> usize {
    (ms / 1000.0 * fps).round().max(0.0) as usize
}

/// Abbildung von einem Pixel der Ausgabe auf einen Punkt im Quellbild (beide in voller Größe):
/// `sx = a*x + b*y + c`, `sy = d*x + e*y + f`, gerechnet auf Pixelmitten.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Correction {
    pub m: [f64; 6],
}

impl Correction {
    fn new(offset: Similarity, width: f64, height: f64, crop: f64) -> Self {
        let k = offset.zoom.exp() * (1.0 - crop);
        let (s, c) = offset.rot.sin_cos();
        let (a, b) = (k * c, k * s);
        let (cx, cy) = (width / 2.0, height / 2.0);
        Self { m: [a, -b, cx + offset.x - a * cx + b * cy, b, a, cy + offset.y - b * cx - a * cy] }
    }

    /// Nur der feste Ausschnitt, ohne Stabilisierung.
    pub fn neutral(width: usize, height: usize, crop: f64) -> Self {
        Self::new(Similarity::IDENTITY, width as f64, height as f64, crop)
    }

    pub fn map(&self, x: f64, y: f64) -> [f64; 2] {
        let m = &self.m;
        [m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5]]
    }
}

/// Messwerte zum letzten Bild, für Anzeige und Protokoll.
#[derive(Clone, Copy, Debug, Default)]
pub struct Status {
    /// Wie sicher die Bewegungsmessung ist (0 bis 1).
    pub confidence: f32,
    /// 0 = Umgebung ruhig, 1 = Person ruhig.
    pub person: f32,
    /// Wie viel der Beschnittreserve gerade genutzt wird (0 bis 1).
    pub reserve_used: f32,
    /// Gesicht im Quellbild in vollen Pixeln.
    pub face: Option<Rect>,
    /// Gesichtserkennung ausgefallen: Selfies werden dann wie Umgebung behandelt.
    pub face_detection_failed: bool,
}

struct Previous {
    luma: Vec<u8>,
    pyramid: Pyramid,
}

pub struct Stabilizer {
    cfg: Config,
    frame: Frame,
    planner: Planner,
    subject: Subject,
    prev: Option<Previous>,
    /// Echte Kameralagen der Bilder im Puffer.
    poses: VecDeque<Similarity>,
    last: Similarity,
    status: Status,
    aw: usize,
    ah: usize,
}

impl Stabilizer {
    pub fn new(cfg: Config) -> Self {
        let (aw, ah) = image::analysis_size(cfg.width, cfg.height);
        let frame = Frame { w: cfg.width as f64, h: cfg.height as f64, crop: cfg.crop.clamp(0.02, 0.4) };
        // Stärke 0..1 -> Grenzfrequenz 2,0..0,28 Hz
        let cutoff = 2.0 * (0.14f64).powf(cfg.strength.clamp(0.0, 1.0));
        Self {
            cfg,
            frame,
            planner: Planner::new(frame, cfg.fps, cfg.lookahead, cutoff),
            subject: Subject::new(aw, ah, cfg.mode, cfg.threaded),
            prev: None,
            poses: VecDeque::new(),
            last: Similarity::IDENTITY,
            status: Status::default(),
            aw,
            ah,
        }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// Größe des Graubildes, das [`push`](Self::push) erwartet.
    pub fn analysis_size(&self) -> (usize, usize) {
        (self.aw, self.ah)
    }

    pub fn status(&self) -> Status {
        self.status
    }

    /// Nächstes Bild als Graubild in Analysegröße.
    ///
    /// Liefert die Korrektur für das Bild, das `lookahead` Bilder zurückliegt, oder `None`,
    /// solange der Puffer noch nicht gefüllt ist.
    pub fn push(&mut self, luma: &[u8]) -> Option<Correction> {
        assert_eq!(luma.len(), self.aw * self.ah, "Graubild hat die falsche Größe");
        let motion = self.measure(luma);
        // Kameralage fortschreiben: Ruhende Dinge behalten ihren Ort in der Welt
        self.last = self.last.then_after(&motion.inverse());
        self.poses.push_back(self.last);
        self.plan()
    }

    /// Am Ende einer Datei: liefert die Korrekturen der Bilder, die noch im Puffer liegen.
    pub fn finish(&mut self) -> Option<Correction> {
        (!self.poses.is_empty()).then(|| self.emit())
    }

    fn plan(&mut self) -> Option<Correction> {
        (self.poses.len() > self.cfg.lookahead).then(|| self.emit())
    }

    fn emit(&mut self) -> Correction {
        let offset = self.planner.next(self.poses.make_contiguous());
        self.poses.pop_front();
        let (rx, ry) = self.frame.room(offset.rot, offset.zoom);
        self.status.reserve_used = (offset.x.abs() / rx.max(1.0)).max(offset.y.abs() / ry.max(1.0)) as f32;
        Correction::new(offset, self.frame.w, self.frame.h, self.frame.crop)
    }

    /// Bewegung des Bildinhalts vom vorigen zum aktuellen Bild, in vollen Pixeln um die Bildmitte.
    fn measure(&mut self, luma: &[u8]) -> Similarity {
        let (w, h) = (self.aw, self.ah);
        let dt = (1.0 / self.cfg.fps) as f32;
        let mut result = Similarity::IDENTITY;
        let duplicate = self.prev.as_ref().is_some_and(|p| image::mean_abs_diff(&p.luma, luma) < 0.02);
        if !duplicate {
            let pyramid = Pyramid::new(luma, w, h);
            if let Some(prev) = self.prev.take() {
                result = self.compare(&prev, &pyramid);
            }
            self.prev = Some(Previous { luma: luma.to_vec(), pyramid });
        }
        self.subject.update(luma, w, h, dt, self.cfg.mode);
        let k = self.cfg.width as f32 / w as f32;
        self.status.person = self.subject.weight();
        self.status.face_detection_failed = self.subject.broken();
        self.status.face = self.subject.face().map(|f| Rect { x: f.x * k, y: f.y * k, w: f.w * k, h: f.h * k });
        result
    }

    fn compare(&mut self, prev: &Previous, cur: &Pyramid) -> Similarity {
        let (w, h) = (self.aw, self.ah);
        let center = [w as f32 / 2.0 - 0.5, h as f32 / 2.0 - 0.5];
        let scale = self.cfg.width as f64 / w as f64;
        let corners = Corners::new(&prev.pyramid.levels[0]);
        let landscape = w >= h;
        let (gx, gy) = if landscape { (10, 6) } else { (6, 10) };

        let mut points = Vec::with_capacity(256);
        let whole = Rect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
        let subject = &self.subject;
        corners.pick(whole, gx, gy, 4, 6, |p| !subject.covers(p), &mut points);
        let mut tracks: Vec<Track> = Vec::with_capacity(points.len());
        track::follow_all(&prev.pyramid, cur, &points, [0.0; 2], 1.0, &mut tracks);
        let around = motion::fit(&tracks, center, 1.0, 12).filter(|f| f.share > 0.2);
        self.status.confidence = around.map_or(0.0, |f| f.share);
        let around = around.map(|f| f.motion);
        let base = around.unwrap_or_default();

        let person = self.subject.face().map(|face| self.follow_person(prev, cur, &corners, face, center, base));
        let motion = match person {
            Some(p) => {
                self.subject.shift(p.1);
                base.mix(&p.0, self.subject.weight() as f64)
            }
            None => base,
        };
        Similarity { x: motion.x * scale, y: motion.y * scale, ..motion }
    }

    /// Bewegung, die Gesicht und Oberkörper ruhig hält, und deren Verschiebung im Bild.
    fn follow_person(&self, prev: &Previous, cur: &Pyramid, corners: &Corners, face: Rect, center: [f32; 2], base: Similarity) -> (Similarity, [f32; 2]) {
        let mut tracks = Vec::with_capacity(96);
        for (area, gx, gy, n, weight) in [(self.subject.head(), 4, 4, 2, 2.0), (self.subject.torso(), 6, 4, 1, 1.0)] {
            let mut pts = Vec::new();
            corners.pick(area.unwrap(), gx, gy, n, 3, |_| true, &mut pts);
            track::follow_all(&prev.pyramid, cur, &pts, [0.0; 2], weight, &mut tracks);
        }
        let q = [(face.center()[0] - center[0]) as f64, (face.center()[1] - center[1]) as f64];
        let fit = motion::fit(&tracks, center, 1.0, 6).filter(|f| f.share > 0.35);
        // Ohne brauchbare Punkte auf der Person gilt an ihrer Stelle die Bewegung der Umgebung
        let to = fit.map_or(base, |f| f.motion).apply(q);
        // Drehung kommt immer aus der Umgebung: Der Horizont ist verlässlicher als ein nickender Kopf
        let turned = Similarity { x: 0.0, y: 0.0, rot: base.rot, zoom: 0.0 }.apply(q);
        let motion = Similarity { x: to[0] - turned[0], y: to[1] - turned[1], rot: base.rot, zoom: 0.0 };
        (motion, [(to[0] - q[0]) as f32, (to[1] - q[1]) as f32])
    }
}
