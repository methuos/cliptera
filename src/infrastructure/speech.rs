//! Local speech recognition: whisper.cpp in a private environment of its own,
//! a multilingual model and a small one that tells languages apart. Installed
//! only when the user asks.
//!
//! On a computer with a suitable NVIDIA card that is the large model, which
//! writes what is said, in dialects too. The conda-forge build for processors
//! uses none of their fast instructions, so elsewhere only the small model is
//! bearable.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::managed_tools::{self, tools_root, BigFile};
use super::process::ProcessSpec;
use super::session;
use crate::services::auto_edit::{PreciseTools, SpeechTools};

/// Pinned to commits so the content behind the URLs can't change.
const MODELS: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1";

struct Model {
    file: &'static str,
    sha256: &'static str,
    size: u64,
}

const LARGE: Model = Model {
    file: "ggml-large-v3-q5_0.bin",
    sha256: "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1",
    size: 1_081_140_203,
};
const SMALL: Model = Model {
    file: "ggml-small-q5_1.bin",
    sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
    size: 190_085_487,
};
/// Tells languages apart.
const TELLER: Model = Model {
    file: "ggml-base-q5_1.bin",
    sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
    size: 59_707_625,
};

/// The build for NVIDIA cards, exactly. Without MKL, which it doesn't use.
#[cfg(windows)]
const CARD_PACKAGE: &str = "whisper.cpp=1.9.3=h4d4711a_0";
#[cfg(not(windows))]
const CARD_PACKAGE: &str = "whisper.cpp=1.9.3=h45f7d0b_0";
/// What the large model needs on the card, in MiB, next to a desktop.
const CARD_MEMORY: u64 = 3_000;
/// Name of the large model where its word times are computed.
const LARGE_WORD_TIMES: &str = "large.v3";
/// What a setup that found the card unsuitable leaves: the driver it saw.
const NO_CARD: &str = "without-card";
/// What the packages for cards take to download: 15 archives, 743 MB.
#[cfg(windows)]
const CARD_DOWNLOAD: f64 = 743e6;
#[cfg(windows)]
const CARD_STEP: &str = "Installing speech recognition (740 MB)";
/// 61 archives, 804 MB.
#[cfg(not(windows))]
const CARD_DOWNLOAD: f64 = 804e6;
#[cfg(not(windows))]
const CARD_STEP: &str = "Installing speech recognition (800 MB)";
/// The oldest card the build has code for: Maxwell on Linux; Pascal (GTX
/// 10 series) on Windows, where it is built for fewer.
const OLDEST_CARD: f64 = if cfg!(windows) { 6.1 } else { 5.0 };

fn home() -> Option<PathBuf> {
    tools_root().ok().map(|root| root.join("speech"))
}

fn executable(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

/// Whether there may be a card for the large model. Cheap.
fn has_card(home: &Path) -> bool {
    if !cfg!(target_arch = "x86_64") {
        return false;
    }
    // With another driver it is worth another try.
    let refused = std::fs::read(home.join(NO_CARD)).ok();
    driver().is_some_and(|driver| refused.is_none_or(|refused| refused != driver))
}

/// What tells the NVIDIA driver apart from another, where there is one.
/// Cheap.
fn driver() -> Option<Vec<u8>> {
    #[cfg(windows)]
    {
        // nvidia-smi comes with the driver, and is replaced with it.
        let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let smi = std::fs::metadata(Path::new(&system).join(r"System32\nvidia-smi.exe")).ok()?;
        let since = smi.modified().ok()?.duration_since(std::time::UNIX_EPOCH);
        let made = since.map_or(0, |since| since.as_secs());
        Some(format!("nvidia-smi {} {made}", smi.len()).into_bytes())
    }
    #[cfg(not(windows))]
    std::fs::read("/proc/driver/nvidia/version").ok()
}

/// whisper-cli in a conda environment: `bin` on Linux, `Library\bin` on
/// Windows.
fn whisper_in(env: &Path) -> Option<PathBuf> {
    [env.join("bin"), env.join("Library/bin")]
        .iter()
        .map(|dir| executable(dir, "whisper-cli"))
        .find(|path| path.is_file())
}

/// What the driver tells about a graphics card.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Card {
    /// MiB.
    memory: u64,
    /// The card's generation, e.g. 6.1.
    compute: f64,
    /// The driver's major version, e.g. 580.
    driver: u32,
}

impl Card {
    /// The build for cards needs CUDA 12 (driver 525 on) and a card made since
    /// 2014 (Maxwell, 5.0).
    fn suits(&self) -> bool {
        self.memory >= CARD_MEMORY && self.compute >= OLDEST_CARD && self.driver >= 525
    }
}

/// The card with the most memory, if the driver answers. Blocking.
fn card() -> Option<Card> {
    let mut command = ProcessSpec::new("nvidia-smi")
        .args([
            "--query-gpu=memory.total,compute_cap,driver_version",
            "--format=csv,noheader,nounits",
        ])
        .to_command();
    let (_, listing, _) = run_within(&mut command, Duration::from_secs(30))?;
    largest_card(&listing)
}

/// `4096, 6.1, 580.196.07`, one line for each card.
fn largest_card(listing: &str) -> Option<Card> {
    let card = |line: &str| {
        let mut fields = line.split(',').map(str::trim);
        let memory = fields.next()?.parse().ok()?;
        let compute = fields.next()?.parse().ok()?;
        let driver = fields.next()?.split('.').next()?.parse().ok()?;
        Some(Card {
            memory,
            compute,
            driver,
        })
    };
    listing
        .lines()
        .filter_map(card)
        .max_by_key(|card| card.memory)
}

/// Runs a program for `limit` at most. Its success, output and errors.
fn run_within(
    command: &mut std::process::Command,
    limit: Duration,
) -> Option<(bool, String, String)> {
    run_while(command, limit, &|| true)
}

/// Like [`run_within`], but also ended as soon as `goes_on` answers `false`.
fn run_while(
    command: &mut std::process::Command,
    limit: Duration,
    goes_on: &dyn Fn() -> bool,
) -> Option<(bool, String, String)> {
    let dir = session::scratch().ok()?;
    let (out, err) = (dir.path().join("out"), dir.path().join("err"));
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::fs::File::create(&out).ok()?)
        .stderr(std::fs::File::create(&err).ok()?)
        .spawn()
        .ok()?;
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < limit && goes_on() => {
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => {
                if goes_on() {
                    tracing::warn!("{:?} did not answer in time", command.get_program());
                }
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let read = |path| String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()).into();
    Some((status.success(), read(&out), read(&err)))
}

/// The tools that are installed; those for the card only where there is one.
pub fn locate() -> Option<SpeechTools> {
    let home = home()?;
    if has_card(&home) {
        // The small model isn't offered where the large one can run.
        return with_card(&home);
    }
    let model = home.join(SMALL.file);
    if !model.is_file() {
        return None;
    }
    // One on PATH wins over the managed one: a build made for the machine
    // (AVX2, GPU) is several times faster than the portable package.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let binary = std::env::split_paths(&path)
        .map(|dir| executable(&dir, "whisper-cli"))
        .find(|p| p.is_file())
        .or_else(|| whisper_in(&home.join("env")))?;
    Some(SpeechTools {
        binary,
        model,
        precise: None,
    })
}

fn with_card(home: &Path) -> Option<SpeechTools> {
    let precise = PreciseTools {
        word_times: LARGE_WORD_TIMES,
        language_model: home.join(TELLER.file),
    };
    let binary = whisper_in(&home.join("env-card"))?;
    let model = home.join(LARGE.file);
    let there = [&binary, &model, &precise.language_model];
    let complete = there.iter().all(|p| p.is_file());
    complete.then_some(SpeechTools {
        binary,
        model,
        precise: Some(precise),
    })
}

/// What setting up downloads, as far as it isn't there.
pub fn setup_size() -> &'static str {
    match home() {
        Some(home) if has_card(&home) => "2 GB",
        _ => "240 MB",
    }
}

/// The simpler recognition of earlier versions is installed.
pub fn replaces_simpler() -> bool {
    home().is_some_and(|home| has_card(&home) && home.join(SMALL.file).is_file())
}

/// The app's loader path points at the media runtime; a managed whisper must
/// load its own libraries.
pub fn environment(command: &mut std::process::Command, binary: &Path) {
    if home().is_some_and(|home| binary.starts_with(home)) {
        command.env_remove("LD_LIBRARY_PATH");
    }
}

/// `path` as whisper-cli can open it. On Windows it reads its command line
/// in the system's code page (its cli.cpp says so), which has no room for
/// most letters of other languages: a folder named in them, a Windows user's
/// for one, which every model and sound file is in, is given by its short
/// name, all ASCII. Elsewhere, and when there is no short name, the path is
/// given as it is.
pub fn arg(path: &Path) -> std::ffi::OsString {
    #[cfg(windows)]
    if !path.to_str().is_some_and(str::is_ascii) {
        if let Some(short) = short_path(path) {
            return short;
        }
    }
    path.as_os_str().to_owned()
}

/// A file `name`d in `dir` that whisper-cli is to write, as it can write it.
pub fn arg_in(dir: &Path, name: &str) -> std::ffi::OsString {
    let mut path = PathBuf::from(arg(dir));
    path.push(name);
    path.into_os_string()
}

/// The 8.3 name Windows gives an existing file or folder, if it is ASCII.
/// Volumes can be set up without such names.
#[cfg(windows)]
fn short_path(path: &Path) -> Option<std::ffi::OsString> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a NUL-terminated string; with no buffer it answers the size
    // needed, NUL included.
    let needed = unsafe { GetShortPathNameW(wide.as_ptr(), std::ptr::null_mut(), 0) };
    if needed == 0 {
        return None;
    }
    let mut buffer = vec![0u16; needed as usize];
    // SAFETY: the buffer holds `needed` characters; it answers how many it
    // wrote, NUL left out.
    let written = unsafe { GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), needed) };
    if written == 0 || written >= needed {
        return None;
    }
    buffer.truncate(written as usize);
    let short = std::ffi::OsString::from_wide(&buffer);
    short.to_str().is_some_and(str::is_ascii).then_some(short)
}

/// Reports what a setup does.
pub struct Setup<'a> {
    /// Receives each phase and how much of it is done.
    pub progress: &'a dyn Fn(&str, Option<f32>),
    /// Set to give up. What was downloaded so far is kept for the next time.
    pub stop: &'a AtomicBool,
}

impl Setup<'_> {
    fn goes_on(&self) -> bool {
        !self.stop.load(Ordering::Relaxed)
    }

    fn step<'a>(&'a self, text: &'a str) -> Step<'a> {
        let step = Step {
            text,
            shown: Cell::new(None),
            setup: self,
        };
        step.show(0.0);
        step
    }
}

/// One phase with a known length, reported once per percent.
struct Step<'a> {
    text: &'a str,
    shown: Cell<Option<u32>>,
    setup: &'a Setup<'a>,
}

impl Step<'_> {
    fn show(&self, share: f64) -> bool {
        let percent = Some((share * 100.0) as u32);
        if self.shown.replace(percent) != percent {
            (self.setup.progress)(self.text, Some(share as f32));
        }
        self.setup.goes_on()
    }
}

/// Blocking.
pub fn install(setup: &Setup) -> Result<(), String> {
    let home = home().ok_or("Cannot locate the per-user data folder")?;
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    let lock = std::fs::File::create(home.join("install.lock")).map_err(|e| e.to_string())?;
    wait_for_lock(&lock, setup)?;
    if has_card(&home) {
        match card() {
            Some(card) if card.suits() => {
                // A problem with the download is the user's to know about;
                // nothing about the card is decided from it.
                install_for_card(&home, setup)?;
                let check = card_check(&home, setup);
                if !setup.goes_on() {
                    return Err(managed_tools::STOPPED.into());
                }
                match check {
                    CardCheck::Works => return Ok(()),
                    CardCheck::Busy => return Err(CARD_BUSY.into()),
                    CardCheck::Fails => {
                        tracing::warn!("The graphics card can't run speech recognition")
                    }
                }
            }
            card => tracing::info!("No graphics card for speech recognition: {card:?}"),
        }
        // Until another driver comes.
        let driver = driver().unwrap_or_default();
        std::fs::write(home.join(NO_CARD), driver).map_err(|e| e.to_string())?;
    }
    install_simple(&home, setup)
}

/// One that was just cancelled may still be putting its things away: a model
/// being loaded for the check, a package tool being stopped. It is waited
/// for, as long as the user doesn't cancel this one too.
fn wait_for_lock(lock: &std::fs::File, setup: &Setup) -> Result<(), String> {
    let started = std::time::Instant::now();
    let mut told = false;
    loop {
        if fs2::FileExt::try_lock_exclusive(lock).is_ok() {
            return Ok(());
        }
        if !setup.goes_on() {
            return Err(managed_tools::STOPPED.into());
        }
        let waited = started.elapsed();
        if waited > LOCK_PATIENCE {
            return Err("Subtitles are already being set up in another Cliptera window".into());
        }
        if !told && waited > Duration::from_millis(500) {
            (setup.progress)("Finishing the setup that was cancelled", None);
            told = true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Longer than a stopped setup takes to end, shorter than another window's
/// whole setup.
const LOCK_PATIENCE: Duration = Duration::from_secs(60);

const CARD_BUSY: &str = "The graphics card couldn't be used right now. Close games and \
    other programs that use it, or restart the computer, then set up subtitles again.";

fn download(
    model: &Model,
    base: &str,
    home: &Path,
    progress: &dyn Fn(f64) -> bool,
) -> Result<(), String> {
    let file = BigFile {
        url: &format!("{base}/{}", model.file),
        sha256: model.sha256,
        size: model.size,
    };
    managed_tools::download_big(&file, &home.join(model.file), progress)
}

fn install_for_card(home: &Path, setup: &Setup) -> Result<(), String> {
    let env = home.join("env-card");
    if whisper_in(&env).is_none() {
        let step = setup.step(CARD_STEP);
        let most = Cell::new(0);
        managed_tools::create_environment(&env, CARD_PACKAGE, true, &|bytes| {
            // Unpacking follows the download.
            most.set(most.get().max(bytes));
            step.show((most.get() as f64 / CARD_DOWNLOAD).min(0.99))
        })?;
    }
    let step = setup.step("Downloading the speech model (1.1 GB)");
    download(&LARGE, MODELS, home, &|share| step.show(share))?;
    download(&TELLER, MODELS, home, &|_| setup.goes_on())?;
    (setup.progress)("Checking speech recognition", None);
    with_card(home)
        .map(|_| ())
        .ok_or_else(|| "Speech recognition is missing after the installation".into())
}

#[derive(Debug, PartialEq)]
enum CardCheck {
    Works,
    /// Possibly another time.
    Busy,
    Fails,
}

/// Recognises a second of silence on the card. A setup that is stopped ends
/// it at once.
fn card_check(home: &Path, setup: &Setup) -> CardCheck {
    let Some(tools) = with_card(home) else {
        return CardCheck::Fails;
    };
    let Ok(dir) = session::scratch() else {
        return CardCheck::Busy;
    };
    let wav = dir.path().join("silence.wav");
    if std::fs::write(&wav, silence()).is_err() {
        return CardCheck::Busy;
    }
    let spec = ProcessSpec::new(&tools.binary)
        .arg("-m")
        .arg(arg(&tools.model))
        .arg("-f")
        .arg(arg(&wav));
    let mut command = spec.to_command();
    environment(&mut command, &tools.binary);
    // Loading the model from a slow disk takes a while.
    match run_while(&mut command, Duration::from_secs(5 * 60), &|| {
        setup.goes_on()
    }) {
        None => CardCheck::Busy,
        Some((worked, _, log)) => judge_card(worked, &log),
    }
}

fn judge_card(worked: bool, log: &str) -> CardCheck {
    if worked && uses_card(log) {
        CardCheck::Works
    } else if log.contains("out of memory") {
        CardCheck::Busy
    } else {
        tracing::warn!("Speech recognition on the card: {log}");
        CardCheck::Fails
    }
}

/// `whisper_backend_init_gpu: using CUDA0 backend`
pub fn uses_card(log: &str) -> bool {
    log.lines()
        .any(|line| line.contains("using CUDA") && line.contains("backend"))
}

/// A second of 16 kHz mono silence.
fn silence() -> Vec<u8> {
    let data = 32_000u32;
    let mut wav = Vec::with_capacity(44 + data as usize);
    wav.extend(b"RIFF");
    wav.extend((36 + data).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    // PCM, mono, 16 000 samples and 32 000 bytes a second, 16 bits.
    for field in [1u16, 1] {
        wav.extend(field.to_le_bytes());
    }
    wav.extend(16_000u32.to_le_bytes());
    wav.extend(32_000u32.to_le_bytes());
    for field in [2u16, 16] {
        wav.extend(field.to_le_bytes());
    }
    wav.extend(b"data");
    wav.extend(data.to_le_bytes());
    wav.resize(44 + data as usize, 0);
    wav
}

fn install_simple(home: &Path, setup: &Setup) -> Result<(), String> {
    let on_path = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .any(|dir| executable(&dir, "whisper-cli").is_file());
    let env = home.join("env");
    let installed = whisper_in(&env).is_some();
    if !on_path && !installed {
        (setup.progress)("Installing speech recognition (about 46 MB)", None);
        managed_tools::create_environment(&env, "whisper.cpp", false, &|_| setup.goes_on())?;
    }
    let step = setup.step("Downloading the speech model (190 MB)");
    download(&SMALL, MODELS, home, &|share| step.show(share))?;
    let tools = locate().ok_or("whisper-cli is missing after the installation")?;
    (setup.progress)("Checking speech recognition", None);
    let mut command = ProcessSpec::new(&tools.binary).arg("--help").to_command();
    environment(&mut command, &tools.binary);
    managed_tools::run_command(&mut command, Duration::from_secs(30))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_is_judged_by_what_its_tools_print() {
        let card = |memory, compute, driver| Card {
            memory,
            compute,
            driver,
        };
        assert_eq!(
            largest_card("4096, 6.1, 580.196.07\n"),
            Some(card(4096, 6.1, 580))
        );
        let two = "2048, 6.1, 580.1\n 8192, 8.6, 580.1 \n";
        assert_eq!(largest_card(two), Some(card(8192, 8.6, 580)));
        for unknown in [
            "NVIDIA-SMI has failed",
            "Field \"compute_cap\" is not valid",
            "",
        ] {
            assert_eq!(largest_card(unknown), None);
        }
        assert!(card(4096, 6.1, 580).suits());
        // Too little memory, too old a card, too old a driver.
        assert!(!card(2048, 6.1, 580).suits());
        assert!(!card(4096, 3.5, 470).suits());
        assert!(!card(6144, 7.5, 470).suits());

        let works = "whisper_backend_init_gpu: using CUDA0 backend\nsystem_info";
        assert_eq!(judge_card(true, works), CardCheck::Works);
        assert_eq!(
            judge_card(true, "whisper_backend_init_gpu: no GPU found"),
            CardCheck::Fails
        );
        let full = "cudaMalloc failed: out of memory\nwhisper_init_state: failed";
        assert_eq!(judge_card(false, full), CardCheck::Busy);
        assert_eq!(
            judge_card(false, "no kernel image is available"),
            CardCheck::Fails
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_hangs_is_given_up() {
        let mut slow = std::process::Command::new("sleep");
        let started = std::time::Instant::now();
        assert_eq!(run_within(slow.arg("30"), Duration::from_millis(300)), None);
        assert!(started.elapsed() < Duration::from_secs(5));
        let mut quick = std::process::Command::new("sh");
        let (worked, out, err) = run_within(
            quick.args(["-c", "echo out; echo err >&2"]),
            Duration::from_secs(10),
        )
        .unwrap();
        assert!(worked && out == "out\n" && err == "err\n");
    }

    #[test]
    fn a_new_setup_waits_for_a_cancelled_one_unless_cancelled_too() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("install.lock");
        let old = std::fs::File::create(&path).unwrap();
        fs2::FileExt::lock_exclusive(&old).unwrap();
        let said = std::sync::Mutex::new(Vec::new());
        let stop = AtomicBool::new(false);
        let progress = |text: &str, _| said.lock().unwrap().push(text.to_owned());
        let setup = Setup {
            progress: &progress,
            stop: &stop,
        };
        let new = std::fs::File::create(&path).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(900));
                fs2::FileExt::unlock(&old).unwrap();
            });
            assert_eq!(wait_for_lock(&new, &setup), Ok(()));
        });
        assert_eq!(
            said.lock().unwrap().as_slice(),
            ["Finishing the setup that was cancelled"]
        );

        fs2::FileExt::unlock(&new).unwrap();
        fs2::FileExt::lock_exclusive(&old).unwrap();
        stop.store(true, Ordering::Relaxed);
        let started = std::time::Instant::now();
        assert_eq!(
            wait_for_lock(&new, &setup).unwrap_err(),
            managed_tools::STOPPED
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn a_stopped_setup_ends_the_program_it_waits_for() {
        let stop = AtomicBool::new(false);
        let started = std::time::Instant::now();
        let mut slow = std::process::Command::new("sleep");
        let watcher = || {
            if started.elapsed() > Duration::from_millis(300) {
                stop.store(true, Ordering::Relaxed);
            }
            !stop.load(Ordering::Relaxed)
        };
        assert_eq!(
            run_while(slow.arg("30"), Duration::from_secs(60), &watcher),
            None
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn whisper_is_given_paths_it_can_open() {
        let dir = tempfile::tempdir().unwrap();
        // A Windows user named in Arabic has the models in such a folder.
        let folder = dir.path().join("أحمد");
        std::fs::create_dir(&folder).unwrap();
        let model = folder.join("ggml-large-v3-q5_0.bin");
        std::fs::write(&model, b"model").unwrap();
        let given = PathBuf::from(arg(&model));
        assert_eq!(std::fs::read(&given).unwrap(), b"model", "{given:?}");
        let written = PathBuf::from(arg_in(&folder, "0"));
        assert_eq!(written.file_name().unwrap(), "0");
        std::fs::write(written.with_extension("json"), b"{}").unwrap();
        assert!(folder.join("0.json").is_file());
        if cfg!(windows) {
            // Short, where the volume has short names, as it does by default.
            assert!(given == model || given.to_str().is_some_and(str::is_ascii));
        } else {
            assert_eq!(given, model);
        }
    }

    #[test]
    fn the_check_sounds_like_one_second_of_wav() {
        let wav = silence();
        assert_eq!(wav.len(), 44 + 32_000);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[36..40], b"data");
    }
}
