//! Der kleine Ausschnitt der OBS-Schnittstelle, den das Plugin braucht (ab OBS 28).
//!
//! Von Hand deklariert, damit weder OBS-Quellcode noch SDK zum Bauen nötig sind.

#![allow(non_camel_case_types)]

use std::ffi::{c_char, c_int, c_void};

macro_rules! opaque {
    ($($name:ident),*) => { $(#[repr(C)] pub struct $name { _p: [u8; 0] })* };
}
opaque!(obs_module_t, obs_source_t, obs_data_t, obs_properties_t, obs_property_t);
opaque!(gs_effect_t, gs_eparam_t, gs_texture_t, gs_texrender_t, gs_stagesurf_t);

pub const OBS_SOURCE_TYPE_FILTER: c_int = 1;
pub const OBS_SOURCE_VIDEO: u32 = 1 << 0;
pub const OBS_SOURCE_ASYNC: u32 = 1 << 2;
pub const OBS_SOURCE_CUSTOM_DRAW: u32 = 1 << 3;
pub const OBS_SOURCE_SRGB: u32 = 1 << 15;

pub const GS_RGBA: c_int = 3;
pub const GS_ZS_NONE: c_int = 0;
pub const GS_CS_SRGB: c_int = 0;
pub const GS_CS_709_SCRGB: c_int = 3;
pub const GS_BLEND_ZERO: c_int = 0;
pub const GS_BLEND_ONE: c_int = 1;
pub const GS_CLEAR_COLOR: u32 = 1;

pub const LOG_WARNING: c_int = 200;
pub const LOG_INFO: c_int = 300;

pub const OBS_COMBO_TYPE_LIST: c_int = 2;
pub const OBS_COMBO_FORMAT_INT: c_int = 1;
pub const OBS_TEXT_INFO: c_int = 3;

#[repr(C, align(16))]
pub struct vec4(pub [f32; 4]);

/// Anfang von `obs_video_info`; der Rest wird nicht gelesen, braucht aber Platz.
#[repr(C)]
pub struct obs_video_info {
    pub graphics_module: *const c_char,
    pub fps_num: u32,
    pub fps_den: u32,
    pub rest: [u64; 32],
}

/// `obs_source_info` bis einschließlich `video_render`. OBS bekommt die Größe mitgeteilt
/// und füllt den Rest mit Nullen, deshalb darf der Aufbau hier enden.
#[repr(C)]
pub struct obs_source_info {
    pub id: *const c_char,
    pub kind: c_int,
    pub output_flags: u32,
    pub get_name: Option<unsafe extern "C" fn(*mut c_void) -> *const c_char>,
    pub create: Option<unsafe extern "C" fn(*mut obs_data_t, *mut obs_source_t) -> *mut c_void>,
    pub destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    pub get_width: Option<unsafe extern "C" fn(*mut c_void) -> u32>,
    pub get_height: Option<unsafe extern "C" fn(*mut c_void) -> u32>,
    pub get_defaults: Option<unsafe extern "C" fn(*mut obs_data_t)>,
    pub get_properties: Option<unsafe extern "C" fn(*mut c_void) -> *mut obs_properties_t>,
    pub update: Option<unsafe extern "C" fn(*mut c_void, *mut obs_data_t)>,
    pub activate: Option<unsafe extern "C" fn(*mut c_void)>,
    pub deactivate: Option<unsafe extern "C" fn(*mut c_void)>,
    pub show: Option<unsafe extern "C" fn(*mut c_void)>,
    pub hide: Option<unsafe extern "C" fn(*mut c_void)>,
    pub video_tick: Option<unsafe extern "C" fn(*mut c_void, f32)>,
    pub video_render: Option<unsafe extern "C" fn(*mut c_void, *mut gs_effect_t)>,
}

pub type ButtonCallback = unsafe extern "C" fn(*mut obs_properties_t, *mut obs_property_t, *mut c_void) -> bool;

#[cfg_attr(windows, link(name = "obs", kind = "raw-dylib"))]
unsafe extern "C" {
    pub fn blog(level: c_int, format: *const c_char, ...);
    pub fn obs_register_source_s(info: *const obs_source_info, size: usize);
    pub fn obs_get_video_info(ovi: *mut obs_video_info) -> bool;
    pub fn obs_get_video_sdr_white_level() -> f32;

    pub fn obs_filter_get_target(filter: *const obs_source_t) -> *mut obs_source_t;
    pub fn obs_filter_get_parent(filter: *const obs_source_t) -> *mut obs_source_t;
    pub fn obs_source_get_base_width(source: *mut obs_source_t) -> u32;
    pub fn obs_source_get_base_height(source: *mut obs_source_t) -> u32;
    pub fn obs_source_get_output_flags(source: *const obs_source_t) -> u32;
    pub fn obs_source_skip_video_filter(filter: *mut obs_source_t);
    pub fn obs_source_default_render(source: *mut obs_source_t);
    pub fn obs_source_video_render(source: *mut obs_source_t);
    pub fn obs_source_set_sync_offset(source: *mut obs_source_t, offset: i64);

    pub fn obs_enter_graphics();
    pub fn obs_leave_graphics();
    pub fn bfree(ptr: *mut c_void);

    pub fn obs_data_get_int(data: *mut obs_data_t, name: *const c_char) -> i64;
    pub fn obs_data_get_bool(data: *mut obs_data_t, name: *const c_char) -> bool;
    pub fn obs_data_set_default_int(data: *mut obs_data_t, name: *const c_char, val: i64);
    pub fn obs_data_set_default_bool(data: *mut obs_data_t, name: *const c_char, val: bool);

    pub fn obs_properties_create() -> *mut obs_properties_t;
    pub fn obs_properties_add_bool(p: *mut obs_properties_t, name: *const c_char, text: *const c_char) -> *mut obs_property_t;
    pub fn obs_properties_add_int_slider(p: *mut obs_properties_t, name: *const c_char, text: *const c_char, min: c_int, max: c_int, step: c_int) -> *mut obs_property_t;
    pub fn obs_properties_add_list(p: *mut obs_properties_t, name: *const c_char, text: *const c_char, kind: c_int, format: c_int) -> *mut obs_property_t;
    pub fn obs_properties_add_text(p: *mut obs_properties_t, name: *const c_char, text: *const c_char, kind: c_int) -> *mut obs_property_t;
    pub fn obs_properties_add_button2(p: *mut obs_properties_t, name: *const c_char, text: *const c_char, cb: ButtonCallback, data: *mut c_void) -> *mut obs_property_t;
    pub fn obs_properties_get(p: *mut obs_properties_t, name: *const c_char) -> *mut obs_property_t;
    pub fn obs_property_list_add_int(p: *mut obs_property_t, name: *const c_char, val: i64) -> usize;
    pub fn obs_property_int_set_suffix(p: *mut obs_property_t, suffix: *const c_char);
    pub fn obs_property_set_long_description(p: *mut obs_property_t, text: *const c_char);
    pub fn obs_property_set_description(p: *mut obs_property_t, text: *const c_char);

    pub fn gs_effect_create(code: *const c_char, name: *const c_char, error: *mut *mut c_char) -> *mut gs_effect_t;
    pub fn gs_effect_destroy(effect: *mut gs_effect_t);
    pub fn gs_effect_get_param_by_name(effect: *const gs_effect_t, name: *const c_char) -> *mut gs_eparam_t;
    pub fn gs_effect_loop(effect: *mut gs_effect_t, name: *const c_char) -> bool;
    pub fn gs_effect_set_float(param: *mut gs_eparam_t, val: f32);
    pub fn gs_effect_set_vec4(param: *mut gs_eparam_t, val: *const vec4);
    pub fn gs_effect_set_texture(param: *mut gs_eparam_t, val: *mut gs_texture_t);

    pub fn gs_texrender_create(format: c_int, zs: c_int) -> *mut gs_texrender_t;
    pub fn gs_texrender_destroy(t: *mut gs_texrender_t);
    pub fn gs_texrender_begin_with_color_space(t: *mut gs_texrender_t, cx: u32, cy: u32, space: c_int) -> bool;
    pub fn gs_texrender_end(t: *mut gs_texrender_t);
    pub fn gs_texrender_reset(t: *mut gs_texrender_t);
    pub fn gs_texrender_get_texture(t: *const gs_texrender_t) -> *mut gs_texture_t;

    pub fn gs_stagesurface_create(width: u32, height: u32, format: c_int) -> *mut gs_stagesurf_t;
    pub fn gs_stagesurface_destroy(s: *mut gs_stagesurf_t);
    pub fn gs_stage_texture(dst: *mut gs_stagesurf_t, src: *mut gs_texture_t);
    pub fn gs_stagesurface_map(s: *mut gs_stagesurf_t, data: *mut *mut u8, linesize: *mut u32) -> bool;
    pub fn gs_stagesurface_unmap(s: *mut gs_stagesurf_t);

    pub fn gs_clear(flags: u32, color: *const vec4, depth: f32, stencil: u8);
    pub fn gs_ortho(left: f32, right: f32, top: f32, bottom: f32, znear: f32, zfar: f32);
    pub fn gs_draw_sprite(tex: *mut gs_texture_t, flip: u32, width: u32, height: u32);
    pub fn gs_blend_state_push();
    pub fn gs_blend_state_pop();
    pub fn gs_blend_function(src: c_int, dest: c_int);
    pub fn gs_get_color_space() -> c_int;
    pub fn gs_enable_framebuffer_srgb(enable: bool);
    pub fn gs_framebuffer_srgb_enabled() -> bool;
}
