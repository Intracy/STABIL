//! STABIL ohne OBS: `live` für den Server, `pipe` zum Einbau in eigene Ketten, `file` zum Testen.

mod audio;
mod pipeline;
mod warp;

use audio::AudioLine;
use clap::{Args, Parser, Subcommand, ValueEnum};
use pipeline::{read_frame, Pipeline};
use stabil_core::{lookahead_frames, Config, Mode};
use std::io::{self, Write};
use std::net::TcpListener;
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(name = "stabil", version, about = "Live-Bildstabilisierung für IRL-Streams")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Stream empfangen, stabilisieren und weitersenden (braucht FFmpeg)
    Live(Live),
    /// Rohbilder (yuv420p) von stdin lesen und stabilisiert nach stdout schreiben
    Pipe(Pipe),
    /// Videodatei stabilisieren, zum Testen und Vergleichen (braucht FFmpeg)
    File(File),
}

#[derive(Clone, Copy, ValueEnum)]
enum Subject {
    /// Umgebung, bei Selfies automatisch die Person
    Auto,
    /// Immer die Umgebung
    Umgebung,
    /// Die Person, sobald ein Gesicht zu sehen ist
    Person,
}

#[derive(Args)]
struct Tuning {
    /// Beschnitt in Prozent
    #[arg(long, default_value_t = 12.0, value_parser = in_range::<2, 40>)]
    crop: f64,
    /// Vorausschau in Millisekunden
    #[arg(long, default_value_t = 100.0, value_parser = in_range::<0, 500>)]
    delay: f64,
    /// Stärke von 0 bis 100
    #[arg(long, default_value_t = 65.0, value_parser = in_range::<0, 100>)]
    strength: f64,
    /// Was ruhig stehen soll
    #[arg(long, value_enum, default_value_t = Subject::Auto)]
    subject: Subject,
}

fn in_range<const MIN: i32, const MAX: i32>(s: &str) -> Result<f64, String> {
    let v: f64 = s.parse().map_err(|_| "keine Zahl".to_string())?;
    if v >= MIN as f64 && v <= MAX as f64 { Ok(v) } else { Err(format!("erlaubt ist {MIN} bis {MAX}")) }
}

#[derive(Args)]
struct Encoding {
    /// Video-Encoder von FFmpeg, z. B. libx264, h264_nvenc, h264_videotoolbox
    #[arg(long, default_value = "libx264")]
    encoder: String,
    /// Bitrate des Videos
    #[arg(long, default_value = "6000k")]
    bitrate: String,
    /// Pfad zu FFmpeg
    #[arg(long, default_value = "ffmpeg")]
    ffmpeg: String,
}

#[derive(Args)]
struct Live {
    /// Quelle, z. B. "srt://0.0.0.0:9000?mode=listener"
    #[arg(long = "in")]
    input: String,
    /// Ziel, z. B. "rtmp://127.0.0.1/live/stabil" oder eine srt-Adresse
    #[arg(long = "out")]
    output: String,
    /// Bildgröße der Verarbeitung und Ausgabe
    #[arg(long, default_value = "1920x1080", value_parser = parse_size)]
    size: (usize, usize),
    /// Bilder pro Sekunde
    #[arg(long, default_value = "30", value_parser = parse_fps)]
    fps: Fps,
    /// Quelle hat keinen Ton
    #[arg(long)]
    no_audio: bool,
    #[command(flatten)]
    tuning: Tuning,
    #[command(flatten)]
    enc: Encoding,
}

#[derive(Args)]
struct Pipe {
    #[arg(long, value_parser = parse_size)]
    size: (usize, usize),
    #[arg(long, value_parser = parse_fps)]
    fps: Fps,
    #[command(flatten)]
    tuning: Tuning,
}

#[derive(Args)]
struct File {
    input: String,
    output: String,
    /// Original (gleicher Ausschnitt) links, stabilisiert rechts
    #[arg(long)]
    compare: bool,
    /// Messwerte je Bild als CSV speichern
    #[arg(long)]
    report: Option<String>,
    #[command(flatten)]
    tuning: Tuning,
    #[command(flatten)]
    enc: Encoding,
}

/// Bildrate als Bruch, damit 30000/1001 exakt bleibt.
#[derive(Clone, Debug)]
struct Fps {
    text: String,
    value: f64,
}

fn parse_fps(s: &str) -> Result<Fps, String> {
    let value = match s.split_once('/') {
        Some((a, b)) => a.parse::<f64>().ok().zip(b.parse::<f64>().ok()).map(|(a, b)| a / b),
        None => s.parse().ok(),
    };
    match value {
        Some(v) if (5.0..=240.0).contains(&v) => Ok(Fps { text: s.into(), value: v }),
        _ => Err("erwartet z. B. 30, 60 oder 30000/1001".into()),
    }
}

fn parse_size(s: &str) -> Result<(usize, usize), String> {
    let wh = s.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
    match wh {
        Some((w, h)) if (128..=7680).contains(&w) && (128..=7680).contains(&h) && w % 2 == 0 && h % 2 == 0 => Ok((w, h)),
        _ => Err("erwartet gerade Zahlen, z. B. 1920x1080".into()),
    }
}

fn config(size: (usize, usize), fps: f64, t: &Tuning, threaded: bool) -> Config {
    Config {
        crop: t.crop / 100.0,
        lookahead: lookahead_frames(t.delay, fps),
        strength: t.strength / 100.0,
        mode: match t.subject {
            Subject::Auto => Mode::Auto,
            Subject::Umgebung => Mode::Environment,
            Subject::Person => Mode::Person,
        },
        threaded,
        ..Config::new(size.0, size.1, fps)
    }
}

fn main() -> ExitCode {
    let result = match Cli::parse().cmd {
        Cmd::Pipe(p) => run_pipe(p),
        Cmd::File(f) => run_file(f),
        Cmd::Live(l) => run_live(l),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Fehler: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run_pipe(p: Pipe) -> io::Result<()> {
    let mut pipe = Pipeline::new(config(p.size, p.fps.value, &p.tuning, true), false, None, Box::new(io::stdout()));
    let next = pipe.pool();
    let mut src = io::stdin().lock();
    loop {
        let mut frame = next();
        if !read_frame(&mut src, &mut frame)? || !pipe.push(frame) {
            break;
        }
    }
    pipe.finish().map(|_| ())
}

struct Spec<'a> {
    input: &'a str,
    output: &'a str,
    size: (usize, usize),
    fps: &'a Fps,
    audio: bool,
    live: bool,
    out_width: usize,
    enc: &'a Encoding,
}

fn started(cmd: &mut Command, name: &str) -> io::Result<Child> {
    cmd.spawn().map_err(|e| io::Error::other(format!("{name} lässt sich nicht starten: {e}")))
}

/// Startet FFmpeg als Decoder: lückenlose Rohbilder auf stdout, Ton auf `audio_port`.
fn decoder(s: &Spec, audio_port: Option<u16>) -> io::Result<Child> {
    let (w, h) = s.size;
    let mut c = Command::new(&s.enc.ffmpeg);
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    if s.live {
        c.args(["-analyzeduration", "1500000", "-probesize", "2000000"]);
    }
    c.args(["-i", s.input, "-map", "0:v:0", "-vf"]);
    c.arg(format!(
        "fps={}:start_time=0,scale={w}:{h}:force_original_aspect_ratio=decrease:flags=bicubic,pad={w}:{h}:-1:-1,format=yuv420p",
        s.fps.text
    ));
    c.args(["-f", "rawvideo", "pipe:1"]);
    if let Some(p) = audio_port {
        c.args(["-map", "0:a:0", "-af", "aresample=async=1:first_pts=0", "-ac", "2", "-ar", "48000", "-f", "s16le"]);
        c.arg(format!("tcp://127.0.0.1:{p}"));
    }
    started(c.stdin(Stdio::null()).stdout(Stdio::piped()), "FFmpeg (Empfang)")
}

fn encoder(s: &Spec, audio_port: Option<u16>) -> io::Result<Child> {
    let mut c = Command::new(&s.enc.ffmpeg);
    c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "yuv420p"]);
    c.args(["-s", &format!("{}x{}", s.out_width, s.size.1), "-r", &s.fps.text, "-thread_queue_size", "64", "-i", "pipe:0"]);
    if let Some(p) = audio_port {
        c.args(["-f", "s16le", "-ar", "48000", "-ac", "2", "-thread_queue_size", "512", "-i", &format!("tcp://127.0.0.1:{p}")]);
        c.args(["-map", "0:v", "-map", "1:a", "-c:a", "aac", "-b:a", "160k"]);
    }
    c.args(["-c:v", &s.enc.encoder, "-b:v", &s.enc.bitrate, "-pix_fmt", "yuv420p"]);
    if s.enc.encoder == "libx264" {
        c.args(["-preset", "veryfast"]);
    }
    if s.live {
        // Abstand der Schlüsselbilder: 2 Sekunden, wie Twitch und YouTube es verlangen
        c.args(["-g", &format!("{}", (s.fps.value * 2.0).round()), "-maxrate", &s.enc.bitrate, "-bufsize", &s.enc.bitrate, "-bf", "0"]);
        match s.enc.encoder.as_str() {
            "libx264" => _ = c.args(["-tune", "zerolatency"]),
            e if e.ends_with("_nvenc") => _ = c.args(["-preset", "p5", "-tune", "ll", "-rc", "cbr"]),
            _ => {}
        }
        let scheme = s.output.split("://").next().unwrap_or("");
        match scheme {
            "rtmp" | "rtmps" => _ = c.args(["-f", "flv"]),
            "srt" | "udp" | "tcp" => _ = c.args(["-f", "mpegts"]),
            _ => {}
        }
    }
    started(c.arg(s.output).stdin(Stdio::piped()).stdout(Stdio::null()), "FFmpeg (Ausgabe)")
}

fn local() -> io::Result<(TcpListener, u16)> {
    let l = TcpListener::bind("127.0.0.1:0")?;
    let port = l.local_addr()?.port();
    Ok((l, port))
}

fn run_file(f: File) -> io::Result<()> {
    let info = probe(&f.enc.ffmpeg, &f.input)?;
    let spec = Spec {
        input: &f.input,
        output: &f.output,
        size: info.size,
        fps: &info.fps,
        audio: info.audio,
        live: false,
        out_width: info.size.0 * if f.compare { 2 } else { 1 },
        enc: &f.enc,
    };
    let report = f.report.as_ref().map(std::fs::File::create).transpose()?;
    run(&spec, config(info.size, info.fps.value, &f.tuning, false), f.compare, report)
}

fn run_live(l: Live) -> io::Result<()> {
    let spec = Spec {
        input: &l.input,
        output: &l.output,
        size: l.size,
        fps: &l.fps,
        audio: !l.no_audio,
        live: true,
        out_width: l.size.0,
        enc: &l.enc,
    };
    run(&spec, config(l.size, l.fps.value, &l.tuning, true), false, None)
}

fn run(spec: &Spec, cfg: Config, compare: bool, report: Option<std::fs::File>) -> io::Result<()> {
    let fps = spec.fps.value;
    let interval = Duration::from_secs_f64(1.0 / fps);
    let (line, port) = if spec.audio {
        let (l, p) = local()?;
        (Some(Arc::new(Mutex::new(AudioLine::new(l)))), Some(p))
    } else {
        (None, None)
    };
    // Der Encoder startet erst mit dem ersten Bild, sonst läuft das Ziel in eine Zeitüberschreitung
    let mut out: Option<(Child, Pipeline)> = None;
    let mut parts = Some((compare, report));
    let mut last: Vec<u8> = Vec::new();
    let mut total = 0u64;
    let mut note = Instant::now();
    let mut attempts = 0;
    let mut warned = false;

    'sessions: loop {
        let audio_in = if spec.audio { Some(local()?) } else { None };
        let mut dec = decoder(spec, audio_in.as_ref().map(|a| a.1))?;
        let mut stdout = dec.stdout.take().unwrap();
        let alive = Arc::new(AtomicBool::new(true));
        let audio_thread = audio_in.zip(line.clone()).map(|((l, _), line)| {
            let alive = alive.clone();
            std::thread::spawn(move || audio::receive(l, || alive.load(Ordering::Relaxed), |d| line.lock().unwrap().push(d)))
        });
        let len = warp::frame_len(cfg.width, cfg.height);
        let next: Box<dyn Fn() -> Vec<u8> + Send> = match &out {
            Some((_, p)) => Box::new(p.pool()),
            None => Box::new(move || vec![0; len]),
        };
        let (tx, rx) = sync_channel::<Vec<u8>>((fps / 2.0) as usize);
        let reader = std::thread::spawn(move || loop {
            let mut frame = next();
            match read_frame(&mut stdout, &mut frame) {
                Ok(true) if tx.send(frame).is_ok() => {}
                _ => break,
            }
        });

        let mut received = 0u64;
        let mut due = Instant::now() + interval;
        loop {
            // Solange die Quelle fehlt, das letzte Bild weitersenden, damit das Ziel verbunden bleibt
            let bridging = received == 0 && spec.live && out.is_some();
            let got = if bridging { rx.recv_timeout(due.saturating_duration_since(Instant::now())) } else { rx.recv().map_err(|_| RecvTimeoutError::Disconnected) };
            let frame = match got {
                Ok(f) => {
                    received += 1;
                    f
                }
                Err(RecvTimeoutError::Timeout) => {
                    due += interval;
                    last.clone()
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            if out.is_none() {
                let mut enc = encoder(spec, port)?;
                let sink = Box::new(enc.stdin.take().unwrap());
                let (compare, report) = parts.take().unwrap();
                out = Some((enc, Pipeline::new(cfg, compare, report, sink)));
            }
            if spec.live {
                last.clear();
                last.extend_from_slice(&frame);
            }
            let filler = received == 0;
            total += 1;
            let pipe = &mut out.as_mut().unwrap().1;
            if !pipe.push(frame) {
                alive.store(false, Ordering::Relaxed);
                let _ = dec.kill();
                break 'sessions;
            }
            if filler {
                if let Some(l) = &line {
                    l.lock().unwrap().align(total, fps);
                }
            }
            if !warned && pipe.status().face_detection_failed {
                warned = true;
                eprintln!("Warnung: Die Gesichtserkennung läuft nicht. Selfies werden wie Umgebung behandelt.");
            }
            if spec.live && note.elapsed() > Duration::from_secs(10) {
                note = Instant::now();
                let (s, t) = (pipe.status(), pipe.timing);
                eprintln!(
                    "{total} Bilder | Analyse {:.1} ms | Messung {:.0} % sicher | Bezug {}",
                    t.analysis.as_secs_f64() * 1e3 / t.frames as f64,
                    s.confidence * 100.0,
                    if s.person > 0.5 { "Person" } else { "Umgebung" }
                );
            }
        }
        let _ = reader.join();
        let status = dec.wait()?;
        alive.store(false, Ordering::Relaxed);
        if let Some(t) = audio_thread {
            let _ = t.join();
        }
        if let Some(l) = &line {
            l.lock().unwrap().align(total, fps);
        }
        if !spec.live {
            if received == 0 {
                return Err(io::Error::other(format!("keine Bilder aus {} gelesen ({status})", spec.input)));
            }
            break;
        }
        attempts = if received > 0 { 0 } else { attempts + 1 };
        eprintln!("Quelle beendet, verbinde neu …");
        if attempts == 3 {
            eprintln!("Hinweis: Hat die Quelle keinen Ton, bitte mit --no-audio starten.");
        }
        std::thread::sleep(Duration::from_millis(300));
    }

    drop(line);
    let Some((mut enc, pipe)) = out else { return Ok(()) };
    let finished = pipe.finish();
    let status = enc.wait()?;
    if !status.success() {
        return Err(io::Error::other(format!("Ausgabe nach {} abgebrochen ({status})", spec.output)));
    }
    let (t, render) = finished?;
    let per = |d: Duration| d.as_secs_f64() * 1e3 / t.frames.max(1) as f64;
    eprintln!(
        "{} Bilder. Analyse {:.1} ms (längste {:.1} ms), Ausgabe {:.1} ms je Bild.",
        t.frames,
        per(t.analysis),
        t.worst.as_secs_f64() * 1e3,
        per(render)
    );
    io::stderr().flush()
}

struct Info {
    size: (usize, usize),
    fps: Fps,
    audio: bool,
}

fn probe(ffmpeg: &str, input: &str) -> io::Result<Info> {
    // ffprobe liegt immer neben ffmpeg
    let at = ffmpeg.rfind("ffmpeg").unwrap_or(0);
    let tool = format!("{}{}", &ffmpeg[..at], ffmpeg[at..].replacen("ffmpeg", "ffprobe", 1));
    let ask = |args: &[&str]| -> io::Result<String> {
        let out = Command::new(&tool).args(["-v", "error"]).args(args).args(["-of", "default=nw=1:nk=1", input]).output();
        let out = out.map_err(|e| io::Error::other(format!("ffprobe lässt sich nicht starten: {e}")))?;
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let v = ask(&["-select_streams", "v:0", "-show_entries", "stream=width,height,avg_frame_rate:stream_side_data=rotation"])?;
    let l: Vec<&str> = v.lines().map(str::trim).collect();
    let bad = || io::Error::other(format!("{input} enthält kein lesbares Video"));
    let (mut w, mut h): (usize, usize) = (
        l.first().and_then(|s| s.parse().ok()).ok_or_else(bad)?,
        l.get(1).and_then(|s| s.parse().ok()).ok_or_else(bad)?,
    );
    let fps = l.get(2).and_then(|s| parse_fps(s).ok()).ok_or_else(bad)?;
    // Hochkant-Aufnahmen dreht FFmpeg beim Lesen selbst
    if l.get(3).and_then(|s| s.parse::<f64>().ok()).is_some_and(|r| (r.abs() % 180.0 - 90.0).abs() < 1.0) {
        std::mem::swap(&mut w, &mut h);
    }
    let audio = !ask(&["-select_streams", "a:0", "-show_entries", "stream=codec_type"])?.is_empty();
    Ok(Info { size: (w & !1, h & !1), fps, audio })
}
