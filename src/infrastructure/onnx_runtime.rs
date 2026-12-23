//! ONNX Runtime, which runs the models of "Remove background" and of Auto
//! Director. It is downloaded once for both, when the first of them is set
//! up, and loaded once for as long as Cliptera runs.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use ort::environment::Environment;

use super::managed_tools::{self, tools_root};
use super::speech::{wait_for_lock, Setup};

const PACKAGE: &str = "onnxruntime-cpp=1.32.0";
/// What the package and what it needs take to download.
pub(super) const DOWNLOAD: f64 = 23e6;

/// The folder it is in. "Remove background" was the first to need it.
pub(super) fn home() -> Option<PathBuf> {
    tools_root().ok().map(|root| root.join("cutout"))
}

pub(super) fn library_in(home: &Path) -> Option<PathBuf> {
    let library = home.join(match cfg!(windows) {
        true => "env/Library/bin/onnxruntime.dll",
        false => "env/lib/libonnxruntime.so",
    });
    library.is_file().then_some(library)
}

pub(super) fn library() -> Option<PathBuf> {
    library_in(&home()?)
}

/// Only one Cliptera sets up what is in the folder at a time.
pub(super) fn lock(home: &Path, setup: &Setup, busy: &str) -> Result<std::fs::File, String> {
    std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
    let lock = std::fs::File::create(home.join("install.lock")).map_err(|e| e.to_string())?;
    wait_for_lock(&lock, setup, busy)?;
    Ok(lock)
}

/// Downloads it, unless it is there. Blocking; the folder is locked by who
/// calls this. `progress` receives how many bytes there are.
pub(super) fn install(home: &Path, progress: &dyn Fn(f64) -> bool) -> Result<(), String> {
    if library_in(home).is_some() {
        return Ok(());
    }
    let most = std::cell::Cell::new(0);
    managed_tools::create_environment(&home.join("env"), PACKAGE, false, &|bytes| {
        // Unpacking follows the download.
        most.set(most.get().max(bytes));
        progress((most.get() as f64).min(DOWNLOAD))
    })
}

pub(super) fn load(library: &Path) -> Result<&'static Environment, String> {
    static RUNTIME: OnceLock<Environment> = OnceLock::new();
    static LOADING: Mutex<()> = Mutex::new(());
    let _loading = LOADING.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(runtime) = RUNTIME.get() {
        return Ok(runtime);
    }
    #[cfg(windows)]
    let _with_its_own = {
        use libloading::os::windows::{Library, LOAD_WITH_ALTERED_SEARCH_PATH};
        // SAFETY: the library just installed. Loaded this way Windows finds
        // what it needs beside it, and gives the same one from now on.
        unsafe { Library::load_with_flags(library, LOAD_WITH_ALTERED_SEARCH_PATH) }
            .map_err(|e| e.to_string())?
    };
    let built = ort::init_from(library)
        .map_err(|e| e.to_string())?
        .build()
        .map_err(|e| e.to_string())?;
    Ok(RUNTIME.get_or_init(|| built))
}
