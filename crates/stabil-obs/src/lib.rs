//! STABIL als Filter für OBS Studio.

mod ffi;
mod filter;
mod worker;

use ffi::*;
use filter::{from_raw, Filter, Settings};
use stabil_core::Mode;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};

const ACTIVE: &CStr = c"active";
const CROP: &CStr = c"crop";
const STRENGTH: &CStr = c"strength";
const DELAY: &CStr = c"delay_ms";
const SUBJECT: &CStr = c"subject";
const STATUS: &CStr = c"status";

pub(crate) fn log(level: c_int, text: &str) {
    let text = CString::new(text.replace('\0', " ")).unwrap();
    // SAFETY: Format und Argument sind gültige C-Zeichenketten.
    unsafe { blog(level, c"[stabil] %s".as_ptr(), text.as_ptr()) };
}

/// Ein Fehler im Plugin darf niemals OBS mitreißen.
fn guard<T>(what: &str, fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        log(LOG_WARNING, &format!("Interner Fehler bei {what}"));
        fallback
    })
}

#[no_mangle]
pub extern "C" fn obs_module_set_pointer(_module: *mut obs_module_t) {}

/// Mindestversion der OBS-Schnittstelle: 28.0
#[no_mangle]
pub extern "C" fn obs_module_ver() -> u32 {
    28 << 24
}

#[no_mangle]
pub extern "C" fn obs_module_name() -> *const c_char {
    c"STABIL".as_ptr()
}

#[no_mangle]
pub extern "C" fn obs_module_description() -> *const c_char {
    c"Live-Bildstabilisierung für IRL-Streams".as_ptr()
}

#[no_mangle]
pub extern "C" fn obs_module_load() -> bool {
    let info = obs_source_info {
        id: c"stabil_filter".as_ptr(),
        kind: OBS_SOURCE_TYPE_FILTER,
        output_flags: OBS_SOURCE_VIDEO | OBS_SOURCE_SRGB,
        get_name: Some(get_name),
        create: Some(create),
        destroy: Some(destroy),
        get_width: None,
        get_height: None,
        get_defaults: Some(get_defaults),
        get_properties: Some(get_properties),
        update: Some(update),
        activate: None,
        deactivate: None,
        show: None,
        hide: None,
        video_tick: Some(video_tick),
        video_render: Some(video_render),
    };
    // SAFETY: OBS kopiert die Struktur; die Größe sagt ihm, wo sie endet.
    unsafe { obs_register_source_s(&info, std::mem::size_of::<obs_source_info>()) };
    log(LOG_INFO, concat!("Version ", env!("CARGO_PKG_VERSION"), " geladen"));
    true
}

unsafe extern "C" fn get_name(_: *mut c_void) -> *const c_char {
    c"STABIL Bildstabilisierung".as_ptr()
}

unsafe fn read(data: *mut obs_data_t) -> Settings {
    Settings {
        active: obs_data_get_bool(data, ACTIVE.as_ptr()),
        crop: obs_data_get_int(data, CROP.as_ptr()).clamp(2, 30),
        strength: obs_data_get_int(data, STRENGTH.as_ptr()).clamp(0, 100),
        delay_ms: obs_data_get_int(data, DELAY.as_ptr()).clamp(0, 300),
        mode: match obs_data_get_int(data, SUBJECT.as_ptr()) {
            1 => Mode::Environment,
            2 => Mode::Person,
            _ => Mode::Auto,
        },
    }
}

unsafe extern "C" fn create(settings: *mut obs_data_t, source: *mut obs_source_t) -> *mut c_void {
    Box::into_raw(Box::new(Filter::new(source, read(settings)))).cast()
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    if !data.is_null() {
        guard("destroy", (), || drop(Box::from_raw(data.cast::<Filter>())));
    }
}

unsafe extern "C" fn update(data: *mut c_void, settings: *mut obs_data_t) {
    if let Some(f) = from_raw(data) {
        guard("update", (), || f.update(read(settings)));
    }
}

unsafe extern "C" fn video_tick(data: *mut c_void, _seconds: f32) {
    if let Some(f) = from_raw(data) {
        f.tick();
    }
}

unsafe extern "C" fn video_render(data: *mut c_void, _effect: *mut gs_effect_t) {
    if let Some(f) = from_raw(data) {
        guard("video_render", (), || f.render());
    }
}

unsafe extern "C" fn get_defaults(s: *mut obs_data_t) {
    obs_data_set_default_bool(s, ACTIVE.as_ptr(), true);
    obs_data_set_default_int(s, CROP.as_ptr(), 12);
    obs_data_set_default_int(s, STRENGTH.as_ptr(), 65);
    obs_data_set_default_int(s, DELAY.as_ptr(), 100);
    obs_data_set_default_int(s, SUBJECT.as_ptr(), 0);
}

unsafe extern "C" fn get_properties(data: *mut c_void) -> *mut obs_properties_t {
    let p = obs_properties_create();
    obs_properties_add_bool(p, ACTIVE.as_ptr(), c"Stabilisierung an".as_ptr());

    let subject = obs_properties_add_list(p, SUBJECT.as_ptr(), c"Ruhig halten".as_ptr(), OBS_COMBO_TYPE_LIST, OBS_COMBO_FORMAT_INT);
    obs_property_list_add_int(subject, c"Automatisch (bei Selfies die Person)".as_ptr(), 0);
    obs_property_list_add_int(subject, c"Immer die Umgebung".as_ptr(), 1);
    obs_property_list_add_int(subject, c"Immer die Person, wenn sichtbar".as_ptr(), 2);

    let slider = |name: &CStr, text: &CStr, min, max, step, unit: &CStr, hint: &CStr| {
        let s = obs_properties_add_int_slider(p, name.as_ptr(), text.as_ptr(), min, max, step);
        obs_property_int_set_suffix(s, unit.as_ptr());
        obs_property_set_long_description(s, hint.as_ptr());
    };
    slider(CROP, c"Beschnitt", 2, 30, 1, c" %", c"Mehr Beschnitt gleicht größere Bewegungen aus");
    slider(STRENGTH, c"Stärke", 0, 100, 1, c" %", c"Hoch: sehr ruhig, folgt Schwenks langsamer");
    slider(DELAY, c"Vorausschau", 0, 300, 10, c" ms", c"Macht vor allem Schwenks ruhiger. 100 ms sind ein guter Wert.");

    if let Some(f) = from_raw(data) {
        let text = CString::new(f.describe()).unwrap_or_default();
        obs_properties_add_text(p, STATUS.as_ptr(), text.as_ptr(), OBS_TEXT_INFO);
        obs_properties_add_button2(p, c"refresh".as_ptr(), c"Messwerte aktualisieren".as_ptr(), refresh, data);
        obs_properties_add_button2(p, c"audio".as_ptr(), c"Ton dieser Quelle an die Verzögerung anpassen".as_ptr(), align_audio, data);
    }
    p
}

unsafe extern "C" fn refresh(props: *mut obs_properties_t, _: *mut obs_property_t, data: *mut c_void) -> bool {
    let Some(f) = from_raw(data) else { return false };
    let text = CString::new(f.describe()).unwrap_or_default();
    obs_property_set_description(obs_properties_get(props, STATUS.as_ptr()), text.as_ptr());
    true
}

unsafe extern "C" fn align_audio(_: *mut obs_properties_t, _: *mut obs_property_t, data: *mut c_void) -> bool {
    if let Some(f) = from_raw(data) {
        f.align_audio();
    }
    false
}
