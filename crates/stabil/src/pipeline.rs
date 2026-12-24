//! Verarbeitungskette: Bilder annehmen, messen, puffern, ausgeben.

use crate::warp;
use stabil_core::{image, Config, Correction, Stabilizer, Status};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

type Pool = Arc<Mutex<Vec<Vec<u8>>>>;

fn take(pool: &Pool, len: usize) -> Vec<u8> {
    pool.lock().unwrap().pop().unwrap_or_else(|| vec![0; len])
}

#[derive(Default, Clone, Copy)]
pub struct Timing {
    pub frames: u64,
    pub analysis: Duration,
    pub worst: Duration,
}

struct Render {
    frame: Vec<u8>,
    correction: Correction,
}

/// Nimmt Bilder entgegen und schreibt sie stabilisiert nach `sink`.
pub struct Pipeline {
    stab: Stabilizer,
    waiting: VecDeque<Vec<u8>>,
    luma: Vec<u8>,
    pool: Pool,
    render: Option<SyncSender<Render>>,
    worker: Option<JoinHandle<io::Result<Duration>>>,
    pub timing: Timing,
    report: Option<io::BufWriter<std::fs::File>>,
}

impl Pipeline {
    pub fn new(cfg: Config, compare: bool, report: Option<std::fs::File>, mut sink: Box<dyn Write + Send>) -> Self {
        let (w, h) = (cfg.width, cfg.height);
        let pool: Pool = Arc::default();
        let (tx, rx) = sync_channel::<Render>(2);
        let back = pool.clone();
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).min(8);
        let neutral = Correction::neutral(w, h, cfg.crop);
        let worker = std::thread::spawn(move || {
            let mut spent = Duration::ZERO;
            let mut out = vec![0u8; warp::frame_len(w, h)];
            let mut left = vec![0u8; if compare { out.len() } else { 0 }];
            let mut both = Vec::new();
            while let Ok(job) = rx.recv() {
                let t = Instant::now();
                warp::warp_yuv420(&job.frame, &mut out, w, h, &job.correction, threads);
                spent += t.elapsed();
                if compare {
                    warp::warp_yuv420(&job.frame, &mut left, w, h, &neutral, threads);
                    side_by_side(&left, &out, w, h, &mut both);
                    sink.write_all(&both)?;
                } else {
                    sink.write_all(&out)?;
                }
                back.lock().unwrap().push(job.frame);
            }
            sink.flush()?;
            Ok(spent)
        });
        let mut report = report.map(io::BufWriter::new);
        if let Some(r) = &mut report {
            let _ = writeln!(r, "bild;analyse_ms;sicherheit;person;reserve;m0;m1;m2;m3;m4;m5");
        }
        Self {
            stab: Stabilizer::new(cfg),
            waiting: VecDeque::new(),
            luma: Vec::new(),
            pool,
            render: Some(tx),
            worker: Some(worker),
            timing: Timing::default(),
            report,
        }
    }

    pub fn frame_len(&self) -> usize {
        warp::frame_len(self.stab.config().width, self.stab.config().height)
    }

    pub fn pool(&self) -> impl Fn() -> Vec<u8> + Send + 'static {
        let (pool, len) = (self.pool.clone(), self.frame_len());
        move || take(&pool, len)
    }

    pub fn status(&self) -> Status {
        self.stab.status()
    }

    /// Nächstes Bild. `false`, wenn die Ausgabe nicht mehr existiert.
    pub fn push(&mut self, frame: Vec<u8>) -> bool {
        let t = Instant::now();
        let (w, h) = (self.stab.config().width, self.stab.config().height);
        let (aw, ah) = self.stab.analysis_size();
        image::downscale(&frame, w, h, w, aw, ah, &mut self.luma);
        let correction = self.stab.push(&self.luma);
        let spent = t.elapsed();
        self.timing.frames += 1;
        self.timing.analysis += spent;
        self.timing.worst = self.timing.worst.max(spent);
        self.waiting.push_back(frame);
        match correction {
            Some(c) => {
                self.note(spent, &c);
                self.send(c)
            }
            None => true,
        }
    }

    fn note(&mut self, spent: Duration, c: &Correction) {
        if let Some(r) = &mut self.report {
            let s = self.stab.status();
            let m = c.m.map(|v| format!("{v:.5}")).join(";");
            let ms = spent.as_secs_f64() * 1e3;
            let _ = writeln!(r, "{};{ms:.2};{:.2};{:.2};{:.2};{m}", self.timing.frames, s.confidence, s.person, s.reserve_used);
        }
    }

    fn send(&mut self, correction: Correction) -> bool {
        let frame = self.waiting.pop_front().expect("je Korrektur wartet ein Bild");
        self.render.as_ref().unwrap().send(Render { frame, correction }).is_ok()
    }

    /// Gibt die restlichen Bilder aus und wartet, bis alles geschrieben ist.
    pub fn finish(mut self) -> io::Result<(Timing, Duration)> {
        while let Some(c) = self.stab.finish() {
            self.note(Duration::ZERO, &c);
            if !self.send(c) {
                break;
            }
        }
        drop(self.render.take());
        let render = self.worker.take().unwrap().join().map_err(|_| io::Error::other("Ausgabe abgestürzt"))??;
        Ok((self.timing, render))
    }
}

fn side_by_side(a: &[u8], b: &[u8], w: usize, h: usize, out: &mut Vec<u8>) {
    out.clear();
    let (cw, ch) = (w / 2, h / 2);
    let planes = [(0, w, h), (w * h, cw, ch), (w * h + cw * ch, cw, ch)];
    for (o, pw, ph) in planes {
        for y in 0..ph {
            let r = o + y * pw..o + (y + 1) * pw;
            out.extend_from_slice(&a[r.clone()]);
            out.extend_from_slice(&b[r]);
        }
    }
}

/// Liest genau ein Bild. `false` am Ende des Stroms; ein angeschnittenes Bild wird verworfen.
pub fn read_frame(src: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    match src.read_exact(buf) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}
