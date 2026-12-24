//! Der OBS-Filter: Bilder puffern, Graubild auslesen, verzögert und ruhig ausgeben.

use crate::ffi::*;
use crate::log;
use crate::worker::{Report, Worker};
use stabil_core::{lookahead_frames, Config, Correction, Mode};
use std::collections::VecDeque;
use std::ffi::{CStr, CString};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Zusätzliche Bilder neben der Vorausschau: eins fürs Auslesen der GPU, eins für die Messung.
const PIPELINE_FRAMES: usize = 2;
/// So lange dauert das weiche Ein- und Ausschalten.
const FADE_S: f64 = 0.5;

#[derive(Clone, Copy, PartialEq)]
pub struct Settings {
    pub active: bool,
    pub crop: i64,
    pub strength: i64,
    pub delay_ms: i64,
    pub mode: Mode,
}

#[derive(Clone, Copy, PartialEq)]
struct Format {
    cx: u32,
    cy: u32,
    fps_num: u32,
    fps_den: u32,
}

impl Format {
    fn fps(&self) -> f64 {
        self.fps_num as f64 / self.fps_den.max(1) as f64
    }
}

pub struct Filter {
    context: *mut obs_source_t,
    settings: Mutex<Settings>,
    /// Vor jedem neuen Bild gesetzt, damit nur einmal je Bild gearbeitet wird.
    fresh: AtomicBool,
    /// Gesamtverzögerung in Nanosekunden, für die Anpassung des Tons.
    delay_ns: AtomicU64,
    report: Mutex<Option<Arc<Mutex<Report>>>>,
    gfx: Mutex<Gfx>,
}

// SAFETY: OBS hält `context` am Leben, solange der Filter existiert. Alle GPU-Objekte liegen
// hinter dem Mutex und werden nur im Grafik-Kontext von OBS benutzt.
unsafe impl Send for Filter {}
unsafe impl Sync for Filter {}

struct Slot {
    id: u64,
    tex: *mut gs_texrender_t,
}

struct Gfx {
    effect: *mut gs_effect_t,
    effect_failed: bool,
    built: Option<(Format, Settings)>,
    worker: Option<Worker>,
    /// Gepufferte Bilder, ältestes zuerst.
    ring: VecDeque<Slot>,
    spare: Vec<*mut gs_texrender_t>,
    luma: *mut gs_texrender_t,
    stage: [*mut gs_stagesurf_t; 2],
    staged: Option<u64>,
    next_id: u64,
    corrections: VecDeque<(u64, Correction)>,
    current: Correction,
    neutral: Correction,
    delay: usize,
    fade: f64,
    last_frame: Option<Instant>,
}

impl Filter {
    pub fn new(context: *mut obs_source_t, settings: Settings) -> Self {
        let none = Correction { m: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0] };
        Self {
            context,
            settings: Mutex::new(settings),
            fresh: AtomicBool::new(true),
            delay_ns: AtomicU64::new(0),
            report: Mutex::new(None),
            gfx: Mutex::new(Gfx {
                effect: null_mut(),
                effect_failed: false,
                built: None,
                worker: None,
                ring: VecDeque::new(),
                spare: Vec::new(),
                luma: null_mut(),
                stage: [null_mut(); 2],
                staged: None,
                next_id: 0,
                corrections: VecDeque::new(),
                current: none,
                neutral: none,
                delay: 0,
                fade: 1.0,
                last_frame: None,
            }),
        }
    }

    pub fn update(&self, s: Settings) {
        *self.settings.lock().unwrap() = s;
    }

    pub fn tick(&self) {
        self.fresh.store(true, Ordering::Relaxed);
    }

    /// Verschiebt den Ton der gefilterten Quelle um die Verzögerung des Bildes.
    pub unsafe fn align_audio(&self) {
        let parent = obs_filter_get_parent(self.context);
        let ns = self.delay_ns.load(Ordering::Relaxed);
        if !parent.is_null() && ns > 0 {
            obs_source_set_sync_offset(parent, ns as i64);
        }
    }

    pub fn describe(&self) -> String {
        let ms = self.delay_ns.load(Ordering::Relaxed) as f64 / 1e6;
        let report = self.report.lock().unwrap().as_ref().map(|r| *r.lock().unwrap());
        let Some(r) = report.filter(|_| ms > 0.0) else {
            return "Noch kein Bild verarbeitet.".into();
        };
        let mut text = format!(
            "Verzögerung gesamt: {ms:.0} ms\nRechenzeit je Bild: {:.1} ms\nMessung sicher zu: {:.0} %\nRuhig gehalten wird: {}",
            r.millis,
            r.status.confidence * 100.0,
            if r.status.person > 0.5 { "die Person" } else { "die Umgebung" }
        );
        if r.status.face_detection_failed {
            text.push_str("\nAchtung: Gesichtserkennung läuft nicht.");
        }
        text
    }

    /// Nur im Grafik-Thread aufrufen.
    pub unsafe fn render(&self) {
        let target = obs_filter_get_target(self.context);
        let parent = obs_filter_get_parent(self.context);
        let size = if target.is_null() { (0, 0) } else { (obs_source_get_base_width(target), obs_source_get_base_height(target)) };
        // Nach einem internen Fehler bleibt das Schloss gesperrt: dann Quelle unverändert zeigen
        let Ok(mut g) = self.gfx.lock() else {
            obs_source_skip_video_filter(self.context);
            return;
        };
        // Sehr kleine Quellen lohnen nicht, ohne Quelle gibt es nichts zu tun
        if parent.is_null() || size.0 < 128 || size.1 < 128 || !g.load_effect() {
            drop(g);
            obs_source_skip_video_filter(self.context);
            return;
        }
        if self.fresh.swap(false, Ordering::Relaxed) {
            self.prepare(&mut g, size);
            g.capture(target, target == parent);
            g.measure();
            g.advance(self.settings.lock().unwrap().active);
        }
        g.draw();
    }

    unsafe fn prepare(&self, g: &mut Gfx, size: (u32, u32)) {
        let mut ovi: obs_video_info = std::mem::zeroed();
        obs_get_video_info(&mut ovi);
        let format = Format { cx: size.0, cy: size.1, fps_num: ovi.fps_num.max(1), fps_den: ovi.fps_den.max(1) };
        // Ein- und Ausschalten allein baut nichts neu auf, sonst gäbe es einen Bildsprung
        let settings = Settings { active: true, ..*self.settings.lock().unwrap() };
        let paused = g.last_frame.is_some_and(|t| t.elapsed() > Duration::from_millis(500));
        g.last_frame = Some(Instant::now());
        if g.built == Some((format, settings)) && !paused {
            return;
        }
        let fps = format.fps();
        let cfg = Config {
            crop: settings.crop as f64 / 100.0,
            strength: settings.strength as f64 / 100.0,
            lookahead: lookahead_frames(settings.delay_ms as f64, fps),
            mode: settings.mode,
            ..Config::new(size.0 as usize, size.1 as usize, fps)
        };
        g.reset(g.built.is_none_or(|b| b.0 != format));
        g.neutral = Correction::neutral(cfg.width, cfg.height, cfg.crop);
        g.current = g.neutral;
        g.delay = cfg.lookahead + PIPELINE_FRAMES;
        g.worker = match Worker::new(cfg) {
            Ok(w) => Some(w),
            Err(e) => {
                log(LOG_WARNING, &format!("Messung startet nicht: {e}"));
                None
            }
        };
        if let Some(w) = &g.worker {
            let (w, h) = (w.size.0 as u32, w.size.1 as u32);
            g.luma = gs_texrender_create(GS_RGBA, GS_ZS_NONE);
            g.stage = std::array::from_fn(|_| gs_stagesurface_create(w, h, GS_RGBA));
        }
        g.built = Some((format, settings));
        *self.report.lock().unwrap() = g.worker.as_ref().map(|w| w.report.clone());
        self.delay_ns.store((g.delay as f64 / fps * 1e9) as u64, Ordering::Relaxed);
        log(LOG_INFO, &format!("{}x{} mit {fps:.2} fps, Verzögerung {:.0} ms", size.0, size.1, g.delay as f64 / fps * 1e3));
    }
}

impl Drop for Filter {
    fn drop(&mut self) {
        // SAFETY: OBS ruft destroy genau einmal auf, danach rendert niemand mehr mit diesem Filter.
        unsafe {
            obs_enter_graphics();
            let g = self.gfx.get_mut().unwrap_or_else(|e| e.into_inner());
            g.reset(true);
            if !g.effect.is_null() {
                gs_effect_destroy(g.effect);
            }
            obs_leave_graphics();
        }
    }
}

impl Gfx {
    unsafe fn load_effect(&mut self) -> bool {
        if self.effect.is_null() && !self.effect_failed {
            let code = CString::new(include_str!("stabil.effect")).unwrap();
            let mut error = null_mut();
            self.effect = gs_effect_create(code.as_ptr(), c"stabil.effect".as_ptr(), &mut error);
            if self.effect.is_null() {
                self.effect_failed = true;
                let why = if error.is_null() { "unbekannt".into() } else { CStr::from_ptr(error).to_string_lossy().into_owned() };
                log(LOG_WARNING, &format!("Shader lädt nicht, Filter bleibt wirkungslos: {why}"));
            }
            bfree(error.cast());
        }
        !self.effect.is_null()
    }

    /// Alles auf Anfang. `free` gibt auch die gepufferten Texturen zurück (andere Bildgröße).
    unsafe fn reset(&mut self, free: bool) {
        self.worker = None;
        self.spare.extend(self.ring.drain(..).map(|s| s.tex));
        if free {
            for t in self.spare.drain(..) {
                gs_texrender_destroy(t);
            }
        }
        if !self.luma.is_null() {
            gs_texrender_destroy(self.luma);
            self.luma = null_mut();
        }
        for s in &mut self.stage {
            if !s.is_null() {
                gs_stagesurface_destroy(*s);
                *s = null_mut();
            }
        }
        self.staged = None;
        self.next_id = 0;
        self.corrections.clear();
        self.built = None;
    }

    fn format(&self) -> Format {
        self.built.expect("prepare lief vorher").0
    }

    /// Legt das aktuelle Bild der Quelle in den Puffer.
    unsafe fn capture(&mut self, target: *mut obs_source_t, first: bool) {
        let Format { cx, cy, .. } = self.format();
        while self.ring.len() > self.delay {
            self.spare.push(self.ring.pop_front().unwrap().tex);
        }
        let tex = self.spare.pop().unwrap_or_else(|| gs_texrender_create(GS_RGBA, GS_ZS_NONE));
        gs_texrender_reset(tex);
        gs_blend_state_push();
        gs_blend_function(GS_BLEND_ONE, GS_BLEND_ZERO);
        if gs_texrender_begin_with_color_space(tex, cx, cy, GS_CS_SRGB) {
            gs_clear(GS_CLEAR_COLOR, &vec4([0.0; 4]), 0.0, 0);
            gs_ortho(0.0, cx as f32, 0.0, cy as f32, -100.0, 100.0);
            let direct = obs_source_get_output_flags(target) & (OBS_SOURCE_CUSTOM_DRAW | OBS_SOURCE_ASYNC) == 0;
            if first && direct {
                obs_source_default_render(target);
            } else {
                obs_source_video_render(target);
            }
            gs_texrender_end(tex);
        }
        gs_blend_state_pop();
        self.ring.push_back(Slot { id: self.next_id, tex });
        self.next_id += 1;
    }

    /// Holt das Graubild des vorigen Bildes ab und stößt das des aktuellen an.
    ///
    /// Durch den Versatz um ein Bild muss die CPU nicht auf die GPU warten.
    unsafe fn measure(&mut self) {
        let Some(worker) = &self.worker else { return };
        let (w, h) = worker.size;
        if let Some(id) = self.staged.take() {
            let surface = self.stage[(id % 2) as usize];
            let (mut data, mut pitch) = (null_mut::<u8>(), 0u32);
            if gs_stagesurface_map(surface, &mut data, &mut pitch) {
                let mut luma = Vec::with_capacity(w * h);
                for y in 0..h {
                    let row = std::slice::from_raw_parts(data.add(y * pitch as usize), w * 4);
                    luma.extend(row.chunks_exact(4).map(|p| p[0]));
                }
                gs_stagesurface_unmap(surface);
                worker.submit(id, luma);
            }
        }
        let Format { cx, cy, .. } = self.format();
        let newest = self.ring.back().unwrap();
        let source = gs_texrender_get_texture(newest.tex);
        if source.is_null() {
            return;
        }
        gs_texrender_reset(self.luma);
        gs_blend_state_push();
        gs_blend_function(GS_BLEND_ONE, GS_BLEND_ZERO);
        let srgb = gs_framebuffer_srgb_enabled();
        gs_enable_framebuffer_srgb(false);
        if gs_texrender_begin_with_color_space(self.luma, w as u32, h as u32, GS_CS_SRGB) {
            gs_ortho(0.0, w as f32, 0.0, h as f32, -100.0, 100.0);
            self.set_vec4(c"texel", [1.0 / cx as f32, 1.0 / cy as f32, 0.25 / w as f32, 0.25 / h as f32]);
            gs_effect_set_texture(self.param(c"image"), source);
            while gs_effect_loop(self.effect, c"Luma".as_ptr()) {
                gs_draw_sprite(source, 0, w as u32, h as u32);
            }
            gs_texrender_end(self.luma);
            gs_stage_texture(self.stage[(newest.id % 2) as usize], gs_texrender_get_texture(self.luma));
            self.staged = Some(newest.id);
        }
        gs_enable_framebuffer_srgb(srgb);
        gs_blend_state_pop();
    }

    /// Wählt die Korrektur für das Bild, das jetzt an der Reihe ist.
    fn advance(&mut self, active: bool) {
        if let Some(w) = &self.worker {
            self.corrections.extend(w.poll());
        }
        let show = self.ring.front().map_or(0, |s| s.id);
        // Kommt eine Korrektur zu spät, gilt einfach die letzte weiter
        while self.corrections.front().is_some_and(|c| c.0 <= show) {
            self.current = self.corrections.pop_front().unwrap().1;
        }
        let step = 1.0 / (FADE_S * self.format().fps());
        self.fade = if active { (self.fade + step).min(1.0) } else { (self.fade - step).max(0.0) };
    }

    unsafe fn draw(&self) {
        let Some(slot) = self.ring.front() else { return };
        let tex = gs_texrender_get_texture(slot.tex);
        if tex.is_null() {
            return;
        }
        let Format { cx, cy, .. } = self.format();
        let f = self.fade * self.fade * (3.0 - 2.0 * self.fade);
        let m: [f32; 6] = std::array::from_fn(|i| (self.neutral.m[i] + (self.current.m[i] - self.neutral.m[i]) * f) as f32);
        self.set_vec4(c"row_x", [m[0], m[1], m[2], cx as f32]);
        self.set_vec4(c"row_y", [m[3], m[4], m[5], cy as f32]);
        self.set_vec4(c"texel", [1.0 / cx as f32, 1.0 / cy as f32, 0.0, 0.0]);
        let hdr = gs_get_color_space() == GS_CS_709_SCRGB;
        gs_effect_set_float(self.param(c"multiplier"), if hdr { obs_get_video_sdr_white_level() / 80.0 } else { 1.0 });
        gs_effect_set_texture(self.param(c"image"), tex);
        let srgb = gs_framebuffer_srgb_enabled();
        gs_enable_framebuffer_srgb(true);
        while gs_effect_loop(self.effect, c"Draw".as_ptr()) {
            gs_draw_sprite(tex, 0, cx, cy);
        }
        gs_enable_framebuffer_srgb(srgb);
    }

    unsafe fn param(&self, name: &CStr) -> *mut gs_eparam_t {
        gs_effect_get_param_by_name(self.effect, name.as_ptr())
    }

    unsafe fn set_vec4(&self, name: &CStr, v: [f32; 4]) {
        gs_effect_set_vec4(self.param(name), &vec4(v));
    }
}

/// Für Aufrufe, die OBS auch ohne Filterinstanz macht.
pub unsafe fn from_raw<'a>(data: *mut std::ffi::c_void) -> Option<&'a Filter> {
    (data.cast_const() != null()).then(|| &*data.cast::<Filter>())
}
