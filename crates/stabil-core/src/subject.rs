//! Person im Selfie: Gesicht finden, Bereich mitführen, entscheiden, ob sie der Bezug ist.

use crate::face::{overlap, Detector};
use crate::track::Rect;
use crate::Mode;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};

/// Ab dieser Gesichtshöhe (Anteil der Bildhöhe) gilt die Aufnahme als Selfie.
const ENTER: f32 = 0.13;
const LEAVE: f32 = 0.09;
/// So lange muss ein Gesicht groß im Bild sein, bis umgeschaltet wird.
const CONFIRM_S: f32 = 0.25;
/// So lange darf das Gesicht fehlen (Kopf gedreht, Hand davor), bevor zurückgeschaltet wird.
const HOLD_S: f32 = 1.5;
/// Dauer des weichen Übergangs zwischen Umgebung und Person.
const BLEND_S: f32 = 0.5;
/// Abstand zwischen zwei Erkennungen.
const EVERY_S: f32 = 0.2;

struct Job {
    luma: Vec<u8>,
    w: usize,
    h: usize,
}

enum Engine {
    /// Erkennung im eigenen Thread, blockiert die Bildverarbeitung nie.
    Thread { jobs: SyncSender<Job>, faces: Receiver<Vec<Rect>>, busy: bool },
    /// Erkennung sofort, für wiederholbare Ergebnisse bei Dateien und Tests.
    Inline(Box<Detector>),
    /// Nicht gewünscht.
    Off,
    /// Gewünscht, aber nicht verfügbar. Es gilt dann immer die Umgebung.
    Broken,
}

pub struct Subject {
    engine: Engine,
    face: Option<Rect>,
    /// Bewegung des Gesichts seit dem Bild, das gerade in der Erkennung steckt.
    moved: [f32; 2],
    since_job: f32,
    since_face: f32,
    large_for: f32,
    active: bool,
    weight: f32,
    size: (f32, f32),
}

impl Subject {
    pub fn new(w: usize, h: usize, mode: Mode, threaded: bool) -> Self {
        let engine = if mode == Mode::Environment {
            Engine::Off
        } else if threaded {
            let (jobs, rx) = sync_channel::<Job>(1);
            let (tx, faces) = sync_channel(1);
            let spawned = std::thread::Builder::new().name("stabil-gesicht".into()).spawn(move || {
                let Ok(detector) = Detector::new(w, h) else { return };
                while let Ok(j) = rx.recv() {
                    let found = detector.detect(&j.luma, j.w, j.h).unwrap_or_default();
                    if tx.send(found).is_err() {
                        break;
                    }
                }
            });
            if spawned.is_ok() { Engine::Thread { jobs, faces, busy: false } } else { Engine::Broken }
        } else {
            Detector::new(w, h).map_or(Engine::Broken, |d| Engine::Inline(Box::new(d)))
        };
        Self {
            engine,
            face: None,
            moved: [0.0; 2],
            since_job: EVERY_S,
            since_face: 0.0,
            large_for: 0.0,
            active: false,
            weight: 0.0,
            size: (w as f32, h as f32),
        }
    }

    /// Gesichtserkennung gewünscht, aber ausgefallen?
    pub fn broken(&self) -> bool {
        matches!(self.engine, Engine::Broken)
    }

    pub fn face(&self) -> Option<Rect> {
        self.face
    }

    /// 0 = Umgebung ist der Bezug, 1 = Person ist der Bezug. Weicher Übergang.
    pub fn weight(&self) -> f32 {
        self.weight * self.weight * (3.0 - 2.0 * self.weight)
    }

    /// Augen- und Stirnpartie. Der Mund bleibt außen vor, damit Sprechen nicht stört.
    pub fn head(&self) -> Option<Rect> {
        self.face.map(|f| Rect { x: f.x - 0.1 * f.w, y: f.y - 0.1 * f.h, w: 1.2 * f.w, h: 0.75 * f.h })
    }

    pub fn torso(&self) -> Option<Rect> {
        self.face.map(|f| Rect { x: f.x - 0.8 * f.w, y: f.y + 1.3 * f.h, w: 2.6 * f.w, h: 2.0 * f.h })
    }

    /// Gehört der Punkt vermutlich zur Person? Solche Punkte zählen nicht zur Umgebung.
    pub fn covers(&self, p: [f32; 2]) -> bool {
        self.face.is_some_and(|f| {
            let head = Rect { x: f.x - 0.35 * f.w, y: f.y - 0.45 * f.h, w: 1.7 * f.w, h: 1.7 * f.h };
            let body = Rect { x: f.x - 1.2 * f.w, y: f.y + 1.1 * f.h, w: 3.4 * f.w, h: self.size.1 };
            head.contains(p) || body.contains(p)
        })
    }

    /// Führt den Bereich mit der gemessenen Bewegung mit.
    pub fn shift(&mut self, d: [f32; 2]) {
        if let Some(f) = &mut self.face {
            f.x += d[0];
            f.y += d[1];
        }
        self.moved = [self.moved[0] + d[0], self.moved[1] + d[1]];
    }

    /// Einmal je Bild aufrufen, nachdem der Bereich mitgeführt wurde.
    pub fn update(&mut self, luma: &[u8], w: usize, h: usize, dt: f32, mode: Mode) {
        self.since_job += dt;
        self.since_face += dt;
        let due = self.since_job >= EVERY_S;
        let mut result = None;
        let mut broken = false;
        match &mut self.engine {
            Engine::Off | Engine::Broken => {}
            Engine::Inline(d) => {
                if due {
                    self.moved = [0.0; 2];
                    self.since_job = 0.0;
                    result = d.detect(luma, w, h).ok();
                }
            }
            Engine::Thread { jobs, faces, busy } => {
                match faces.try_recv() {
                    Ok(f) => {
                        *busy = false;
                        // Das Ergebnis gilt für ein älteres Bild: Bewegung seither nachtragen
                        let m = self.moved;
                        result = Some(f.into_iter().map(|r| Rect { x: r.x + m[0], y: r.y + m[1], ..r }).collect());
                    }
                    Err(TryRecvError::Disconnected) => broken = true,
                    Err(TryRecvError::Empty) => {}
                }
                if due && !*busy && jobs.try_send(Job { luma: luma.to_vec(), w, h }).is_ok() {
                    *busy = true;
                    self.moved = [0.0; 2];
                    self.since_job = 0.0;
                }
            }
        }
        if broken {
            self.engine = Engine::Broken;
        }
        if let Some(faces) = result {
            self.accept(&faces);
        }
        self.decide(dt, mode);
    }

    fn accept(&mut self, faces: &[Rect]) {
        // Bei der bisherigen Person bleiben, sonst das größte Gesicht nehmen
        let same = self.face.and_then(|f| {
            faces.iter().filter(|r| overlap(r, &f) > 0.2).max_by(|a, b| overlap(a, &f).total_cmp(&overlap(b, &f)))
        });
        let largest = faces.iter().max_by(|a, b| a.h.total_cmp(&b.h));
        let pick = match (same, largest) {
            (Some(s), Some(l)) if l.h > 1.6 * s.h && !self.active => Some(*l),
            (Some(s), _) => Some(*s),
            // Aktive Person kurz verloren: nicht auf jemand anderen springen
            (None, Some(l)) if !self.active || self.since_face > HOLD_S * 0.5 => Some(*l),
            _ => None,
        };
        if let Some(r) = pick {
            let blend = |old: f32, new: f32| old + 0.4 * (new - old);
            self.face = Some(match (self.face, same) {
                // Bereich sanft nachziehen, die Erkennung selbst zittert leicht
                (Some(f), Some(_)) if pick == same.copied() => {
                    Rect { x: blend(f.x, r.x), y: blend(f.y, r.y), w: blend(f.w, r.w), h: blend(f.h, r.h) }
                }
                _ => r,
            });
            self.since_face = 0.0;
        }
    }

    fn decide(&mut self, dt: f32, mode: Mode) {
        if let Some(f) = self.face {
            let c = f.center();
            let outside = c[0] < 0.0 || c[1] < 0.0 || c[0] > self.size.0 || c[1] > self.size.1;
            if outside || self.since_face > HOLD_S {
                self.face = None;
            }
        }
        let share = self.face.map_or(0.0, |f| f.h / self.size.1.min(self.size.0));
        let (enter, leave) = if mode == Mode::Person { (0.05, 0.03) } else { (ENTER, LEAVE) };
        self.large_for = if share >= enter { self.large_for + dt } else { 0.0 };
        if self.large_for >= CONFIRM_S {
            self.active = true;
        } else if share < leave {
            self.active = false;
        }
        let step = dt / BLEND_S;
        self.weight = if self.active { (self.weight + step).min(1.0) } else { (self.weight - step).max(0.0) };
    }
}
