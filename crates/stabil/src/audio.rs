//! Tonspur: läuft unverändert durch und bleibt bildgenau zum Video.
//!
//! Bild und Ton kommen lückenlos ab Zeitpunkt null. Bild n gehört damit immer zur Probe
//! n / fps * 48000. Nur an Verbindungsabbrüchen muss die Länge angeglichen werden.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant};

pub const RATE: u64 = 48_000;
const FRAME: u64 = 4; // Stereo mit 16 Bit

pub struct AudioLine {
    tx: Sender<Vec<u8>>,
    /// Bereits weitergegebene Bytes.
    sent: u64,
    /// Bytes, die beim nächsten Abschnitt vorne wegfallen, weil der letzte zu lang war.
    surplus: u64,
}

impl AudioLine {
    /// Öffnet den Ausgang, den der Encoder abholt.
    pub fn new(out: TcpListener) -> Self {
        let (tx, rx) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let Ok((mut s, _)) = out.accept() else { return };
            while let Ok(b) = rx.recv() {
                if s.write_all(&b).is_err() {
                    return;
                }
            }
        });
        Self { tx, sent: 0, surplus: 0 }
    }

    pub fn push(&mut self, mut data: Vec<u8>) {
        let cut = self.surplus.min(data.len() as u64);
        data.drain(..cut as usize);
        self.surplus -= cut;
        self.sent += data.len() as u64;
        let _ = self.tx.send(data);
    }

    /// Gleicht die Länge an die bisher verarbeiteten Bilder an.
    pub fn align(&mut self, frames: u64, fps: f64) {
        let want = (frames as f64 / fps * RATE as f64).round() as u64 * FRAME;
        if self.sent < want {
            let mut missing = want - self.sent;
            self.sent = want;
            self.surplus = 0;
            while missing > 0 {
                let n = missing.min(64 * 1024);
                let _ = self.tx.send(vec![0; n as usize]);
                missing -= n;
            }
        } else {
            self.surplus = self.sent - want;
        }
    }
}

/// Nimmt die Verbindung des Decoders an und liest bis zum Ende.
pub fn receive(listener: TcpListener, alive: impl Fn() -> bool, mut each: impl FnMut(Vec<u8>)) {
    let _ = listener.set_nonblocking(true);
    let mut ended: Option<Instant> = None;
    let mut s = loop {
        match listener.accept() {
            Ok((s, _)) => break s,
            Err(_) => {
                // Decoder beendet, bevor er Ton geschickt hat
                if !alive() && ended.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(200) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    };
    let _ = s.set_nonblocking(false);
    let mut buf = vec![0u8; 16 * 1024];
    let mut rest: Vec<u8> = Vec::new();
    while let Ok(n) = s.read(&mut buf) {
        if n == 0 {
            break;
        }
        rest.extend_from_slice(&buf[..n]);
        let whole = rest.len() / FRAME as usize * FRAME as usize;
        let tail = rest.split_off(whole);
        each(std::mem::replace(&mut rest, tail));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_follows_the_picture() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let mut a = AudioLine::new(l);
        let reader = std::thread::spawn(move || {
            let mut v = Vec::new();
            std::net::TcpStream::connect(("127.0.0.1", port)).unwrap().read_to_end(&mut v).unwrap();
            v
        });
        a.push(vec![1; 4 * 48_000]); // 1 s Ton zu 0,5 s Bild: 0,5 s zu viel
        a.align(15, 30.0);
        a.push(vec![2; 4 * 48_000]); // davon fallen 0,5 s weg
        a.align(60, 30.0); // 2 s Bild, 1,5 s Ton: Rest wird Stille
        drop(a);
        let v = reader.join().unwrap();
        assert_eq!(v.len(), 4 * 96_000);
        assert_eq!(v[4 * 48_000 + 4 * 24_000 - 1], 2);
        assert_eq!(v[4 * 48_000 + 4 * 24_000], 0);
    }
}
