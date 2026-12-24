//! Messung und Planung im eigenen Thread, damit OBS nie auf sie wartet.

use stabil_core::{Config, Correction, Stabilizer, Status};
use std::sync::mpsc::{channel, sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

struct Job {
    id: u64,
    luma: Vec<u8>,
}

#[derive(Clone, Copy, Default)]
pub struct Report {
    pub status: Status,
    /// Gleitendes Mittel der Rechenzeit je Bild in Millisekunden.
    pub millis: f32,
}

pub struct Worker {
    jobs: SyncSender<Job>,
    results: Receiver<(u64, Correction)>,
    pub report: Arc<Mutex<Report>>,
    pub size: (usize, usize),
}

impl Worker {
    pub fn new(cfg: Config) -> std::io::Result<Self> {
        let size = stabil_core::image::analysis_size(cfg.width, cfg.height);
        let (jobs, inbox) = sync_channel::<Job>(4);
        let (outbox, results) = channel();
        let report = Arc::new(Mutex::new(Report::default()));
        let shared = report.clone();
        std::thread::Builder::new().name("stabil-messung".into()).spawn(move || {
            let mut stab = Stabilizer::new(cfg);
            let mut next = 0u64;
            let mut show = 0u64;
            let mut last = Vec::new();
            while let Ok(job) = inbox.recv() {
                let t = Instant::now();
                // Übersprungene Bilder als Wiederholung nachtragen, sonst verrutscht die Zuordnung
                while next < job.id {
                    let fill = if last.is_empty() { &job.luma } else { &last };
                    if !emit(&mut stab, fill, &mut show, &outbox) {
                        return;
                    }
                    next += 1;
                }
                if !emit(&mut stab, &job.luma, &mut show, &outbox) {
                    return;
                }
                next += 1;
                last = job.luma;
                let mut r = shared.lock().unwrap();
                let ms = t.elapsed().as_secs_f32() * 1e3;
                r.millis = if r.millis == 0.0 { ms } else { r.millis * 0.95 + ms * 0.05 };
                r.status = stab.status();
            }
        })?;
        Ok(Self { jobs, results, report, size })
    }

    /// Reicht ein Graubild weiter. Bei Überlast wird es ausgelassen, nie gewartet.
    pub fn submit(&self, id: u64, luma: Vec<u8>) {
        let _ = self.jobs.try_send(Job { id, luma });
    }

    pub fn poll(&self) -> impl Iterator<Item = (u64, Correction)> + '_ {
        self.results.try_iter()
    }
}

fn emit(stab: &mut Stabilizer, luma: &[u8], show: &mut u64, out: &std::sync::mpsc::Sender<(u64, Correction)>) -> bool {
    match stab.push(luma) {
        Some(c) => {
            *show += 1;
            out.send((*show - 1, c)).is_ok()
        }
        None => true,
    }
}
