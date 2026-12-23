//! The small part of the libmpv C API Cliptera uses, resolved at runtime.
//!
//! Loading the library with `dlopen` (rather than linking it) means a
//! missing or broken libmpv is an error Cliptera can report, not a failure
//! to start. Constants mirror `mpv/client.h` and `mpv/render.h` (client API
//! 2.x); they are part of libmpv's stable ABI.

use std::ffi::{c_char, c_int, c_void, CStr};

use libloading::Library;

pub enum Handle {}
pub enum RenderContext {}

pub const FORMAT_STRING: c_int = 1;
pub const FORMAT_FLAG: c_int = 3;
pub const FORMAT_INT64: c_int = 4;
pub const FORMAT_DOUBLE: c_int = 5;
pub const FORMAT_NODE: c_int = 6;
pub const FORMAT_NODE_ARRAY: c_int = 7;
pub const FORMAT_NODE_MAP: c_int = 8;
#[repr(C)]
pub union NodeValue {
    pub double: f64,
    pub int: i64,
    pub list: *mut NodeList,
    pub string: *mut c_char,
}
#[repr(C)]
pub struct Node {
    pub value: NodeValue,
    pub format: c_int,
}
#[repr(C)]
pub struct NodeList {
    pub count: c_int,
    pub values: *mut Node,
    pub keys: *mut *mut c_char,
}

pub const EVENT_SHUTDOWN: c_int = 1;
pub const EVENT_LOG_MESSAGE: c_int = 2;
pub const EVENT_GET_PROPERTY_REPLY: c_int = 3;
pub const EVENT_SET_PROPERTY_REPLY: c_int = 4;
pub const EVENT_COMMAND_REPLY: c_int = 5;
pub const EVENT_END_FILE: c_int = 7;
pub const EVENT_FILE_LOADED: c_int = 8;
/// A seek began.
pub const EVENT_SEEK: c_int = 20;
/// Its picture is there.
pub const EVENT_PLAYBACK_RESTART: c_int = 21;
pub const EVENT_PROPERTY_CHANGE: c_int = 22;

pub const END_FILE_REASON_ERROR: c_int = 4;

pub const RENDER_PARAM_INVALID: c_int = 0;
pub const RENDER_PARAM_API_TYPE: c_int = 1;
/// `int*`: 1 = advance the frame without drawing it (render.h, API >= 1.101).
pub const RENDER_PARAM_SKIP_RENDERING: c_int = 13;
pub const RENDER_PARAM_SW_SIZE: c_int = 17;
pub const RENDER_PARAM_SW_FORMAT: c_int = 18;
pub const RENDER_PARAM_SW_STRIDE: c_int = 19;
pub const RENDER_PARAM_SW_POINTER: c_int = 20;
pub const RENDER_UPDATE_FRAME: u64 = 1;

/// Client API major version Cliptera is written against.
const API_MAJOR: u64 = 2;

#[repr(C)]
pub struct Event {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct EventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct EventEndFile {
    pub reason: c_int,
    pub error: c_int,
}

#[repr(C)]
pub struct EventLogMessage {
    pub prefix: *const c_char,
    pub level: *const c_char,
    pub text: *const c_char,
}

#[repr(C)]
pub struct RenderParam {
    pub kind: c_int,
    pub data: *mut c_void,
}

type UpdateCallback = unsafe extern "C" fn(*mut c_void);

/// Function pointers into a loaded libmpv. The pointers stay valid for as
/// long as `_library` is alive, which is as long as this struct.
pub struct Api {
    pub create: unsafe extern "C" fn() -> *mut Handle,
    pub initialize: unsafe extern "C" fn(*mut Handle) -> c_int,
    pub terminate_destroy: unsafe extern "C" fn(*mut Handle),
    pub set_option_string: unsafe extern "C" fn(*mut Handle, *const c_char, *const c_char) -> c_int,
    pub abort_async_command: unsafe extern "C" fn(*mut Handle, u64),
    pub command_async: unsafe extern "C" fn(*mut Handle, u64, *mut *const c_char) -> c_int,
    pub set_property_async:
        unsafe extern "C" fn(*mut Handle, u64, *const c_char, c_int, *mut c_void) -> c_int,
    /// Waits for mpv's core, so never on the UI or the render thread.
    pub get_property: unsafe extern "C" fn(*mut Handle, *const c_char, c_int, *mut c_void) -> c_int,
    pub get_property_async: unsafe extern "C" fn(*mut Handle, u64, *const c_char, c_int) -> c_int,
    pub observe_property: unsafe extern "C" fn(*mut Handle, u64, *const c_char, c_int) -> c_int,
    pub request_log_messages: unsafe extern "C" fn(*mut Handle, *const c_char) -> c_int,
    pub wait_event: unsafe extern "C" fn(*mut Handle, f64) -> *mut Event,
    pub wakeup: unsafe extern "C" fn(*mut Handle),
    pub error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    pub render_context_create:
        unsafe extern "C" fn(*mut *mut RenderContext, *mut Handle, *mut RenderParam) -> c_int,
    pub render_context_set_update_callback:
        unsafe extern "C" fn(*mut RenderContext, Option<UpdateCallback>, *mut c_void),
    pub render_context_update: unsafe extern "C" fn(*mut RenderContext) -> u64,
    pub render_context_render: unsafe extern "C" fn(*mut RenderContext, *mut RenderParam) -> c_int,
    pub render_context_free: unsafe extern "C" fn(*mut RenderContext),
    pub library_name: String,
    pub version: u64,
    _library: Library,
}

#[cfg(target_os = "windows")]
const LIBRARY_NAMES: &[&str] = &["libmpv-2.dll", "mpv-2.dll", "mpv-1.dll"];
#[cfg(not(target_os = "windows"))]
const LIBRARY_NAMES: &[&str] = &["libmpv.so.2", "libmpv.so"];

impl Api {
    /// Loads the first libmpv found and resolves every symbol Cliptera uses.
    pub fn load() -> Result<&'static Api, String> {
        // FFmpeg and its dependencies can register thread-local destructors.
        // Unloading their code before those threads exit causes a crash even
        // after mpv_terminate_destroy has returned. Keep one library mapping
        // for the process lifetime; individual player handles are still freed.
        static API: std::sync::OnceLock<Result<Api, String>> = std::sync::OnceLock::new();
        API.get_or_init(Self::load_once)
            .as_ref()
            .map_err(Clone::clone)
    }

    fn load_once() -> Result<Api, String> {
        let mut failures = Vec::new();
        let managed = std::env::var("CLIPTERA_MPV_LIBRARY").ok();
        for name in managed
            .as_deref()
            .into_iter()
            .chain(LIBRARY_NAMES.iter().copied())
        {
            // SAFETY: loading libmpv runs only its (trusted) initialisers.
            match unsafe { Library::new(name) } {
                Ok(library) => return Self::resolve(library, name),
                Err(err) => failures.push(err.to_string()),
            }
        }
        Err(format!(
            "libmpv not found (install mpv's library, e.g. the libmpv2 package): {}",
            failures.first().map_or("", String::as_str)
        ))
    }

    fn resolve(library: Library, name: &str) -> Result<Api, String> {
        macro_rules! sym {
            ($name:literal) => {
                // SAFETY: the declared signature matches libmpv's client
                // API 2.x, which is checked below before any other use.
                *unsafe { library.get(concat!($name, "\0").as_bytes()) }
                    .map_err(|err| format!("{name} is missing {}: {err}", $name))?
            };
        }
        let client_api_version: unsafe extern "C" fn() -> u64 = sym!("mpv_client_api_version");
        // SAFETY: takes no arguments and only returns a constant.
        let version = unsafe { client_api_version() };
        if version >> 16 != API_MAJOR {
            return Err(format!(
                "{name} has client API {}.{}, Cliptera needs {API_MAJOR}.x",
                version >> 16,
                version & 0xffff
            ));
        }
        #[cfg(target_os = "linux")]
        avoid_slow_gathers(&library);
        Ok(Api {
            create: sym!("mpv_create"),
            initialize: sym!("mpv_initialize"),
            terminate_destroy: sym!("mpv_terminate_destroy"),
            set_option_string: sym!("mpv_set_option_string"),
            abort_async_command: sym!("mpv_abort_async_command"),
            command_async: sym!("mpv_command_async"),
            set_property_async: sym!("mpv_set_property_async"),
            get_property: sym!("mpv_get_property"),
            get_property_async: sym!("mpv_get_property_async"),
            observe_property: sym!("mpv_observe_property"),
            request_log_messages: sym!("mpv_request_log_messages"),
            wait_event: sym!("mpv_wait_event"),
            wakeup: sym!("mpv_wakeup"),
            error_string: sym!("mpv_error_string"),
            render_context_create: sym!("mpv_render_context_create"),
            render_context_set_update_callback: sym!("mpv_render_context_set_update_callback"),
            render_context_update: sym!("mpv_render_context_update"),
            render_context_render: sym!("mpv_render_context_render"),
            render_context_free: sym!("mpv_render_context_free"),
            library_name: name.to_owned(),
            version,
            _library: library,
        })
    }

    /// libmpv's description of an error code.
    pub fn error_text(&self, code: c_int) -> String {
        // SAFETY: mpv_error_string returns a static string for any code.
        unsafe { CStr::from_ptr((self.error_string)(code)) }
            .to_string_lossy()
            .into_owned()
    }
}

/// Reading scattered values at once ("gathering") takes most of Intel's
/// processors of 2015 to 2021 several times longer since a flaw in them was
/// fixed ("Downfall"). FFmpeg doesn't know, and its scaler gathers: half of
/// the work of making a preview's frames small. It has another way, with the
/// same result, for older processors that gather slowly; told that this is
/// one, it takes that (measured 2026-12-22: a quarter less).
///
/// Only where libmpv uses FFmpeg's own libraries, as on Linux; on Windows it
/// contains them and doesn't let them be told.
#[cfg(target_os = "linux")]
fn avoid_slow_gathers(library: &Library) {
    const FIX: &str = "/sys/devices/system/cpu/vulnerabilities/gather_data_sampling";
    /// `AV_CPU_FLAG_SLOW_GATHER`, since FFmpeg 5.0. Older ones ignore it.
    const SLOW_GATHER: c_int = 0x0200_0000;
    if !std::fs::read_to_string(FIX).is_ok_and(|fix| gathers_slowly(&fix)) {
        return;
    }
    // SAFETY: libavutil's functions with the signatures its cpu.h gives
    // them, called before libmpv does anything with FFmpeg. What was found
    // out about the processor stays as it is.
    unsafe {
        let get = library.get::<unsafe extern "C" fn() -> c_int>(b"av_get_cpu_flags\0");
        let force = library.get::<unsafe extern "C" fn(c_int)>(b"av_force_cpu_flags\0");
        if let (Ok(get), Ok(force)) = (get, force) {
            force(get() | SLOW_GATHER);
        }
    }
}

/// What Linux says about the flaw, as "Mitigation: Microcode (locked)".
#[cfg(target_os = "linux")]
fn gathers_slowly(fix: &str) -> bool {
    fix.contains("Mitigation: Microcode")
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn only_a_processor_with_the_fix_gathers_slowly() {
        assert!(gathers_slowly("Mitigation: Microcode\n"));
        assert!(gathers_slowly("Mitigation: Microcode (locked)\n"));
        for other in [
            "Not affected\n",
            "Vulnerable: No microcode\n",
            "Mitigation: AVX disabled, no microcode\n",
            "",
        ] {
            assert!(!gathers_slowly(other), "{other}");
        }
    }
}
