//! Cliptera entry point: the composition root. Builds infrastructure,
//! injects it into the application layer, and hands control to the UI.

// A desktop program on Windows: no console window opens beside it.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use cliptera::app::project::ProjectAction;
use cliptera::app::Action;
use cliptera::app::{AppController, DirectorParts, EditPlayers, EditorParts};
use cliptera::domain::project::is_project;
use cliptera::domain::update::MediaTools;
use cliptera::infrastructure::app_update::{self, GitHubUpdater};
use cliptera::infrastructure::auto_edit::AutoEdit;
use cliptera::infrastructure::cutout::Cutout;
use cliptera::infrastructure::desktop::SystemDesktop;
use cliptera::infrastructure::director::Director;
use cliptera::infrastructure::editor::{Editor, LinkFolder};
use cliptera::infrastructure::ffmpeg::FfmpegRenderer;
use cliptera::infrastructure::ffprobe::FfprobeProbe;
use cliptera::infrastructure::managed_tools::{self, ManagedTools, Started};
use cliptera::infrastructure::mpv::{MpvPlayer, MpvStills};
use cliptera::infrastructure::projects::FileProjectStore;
use cliptera::infrastructure::session::{Places, Session};
use cliptera::infrastructure::signals;
use cliptera::infrastructure::ytdlp::YtDlpBackend;
use cliptera::infrastructure::{
    logging, settings_store::JsonSettingsStore, tool_locator::PathLocator,
    tool_verifier::ProcessToolVerifier,
};
use cliptera::services::auto_edit::AutoEditService;
use cliptera::services::background::Background;
use cliptera::services::cutout::CutoutService;
use cliptera::services::director::DirectorService;
use cliptera::services::editor::{EditorService, KeepNothing, MediaKeeper};
use cliptera::services::media::MediaService;
use cliptera::services::playback::PlaybackBackend;
use cliptera::services::project::ProjectService;
use cliptera::services::render::RenderService;
use cliptera::services::settings::{MemorySettingsStore, SettingsService, SettingsStore};
use cliptera::services::source::SourceService;
use cliptera::services::thumbnails::ThumbnailReader;
use cliptera::services::tools::ToolService;
use cliptera::services::update::{Pending, PendingInstall, UpdateService};
use cliptera::ui::setup::Setup;
use cliptera::ui::waiting::Waited;
use cliptera::{ui, AppError, AppResult};

fn main() -> ExitCode {
    #[cfg(windows)]
    {
        attach_console();
        fail_without_a_box();
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!("{err}");
            eprintln!("cliptera: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Started from a terminal, it writes there all the same: `--help`,
/// `--version`, `--prepare-tools` and the log. Output that is already going
/// somewhere (a pipe, a file) stays there.
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{
        AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE,
    };
    // SAFETY: plain calls without pointers; without a console they fail and
    // change nothing.
    unsafe {
        let error = GetStdHandle(STD_ERROR_HANDLE);
        if error.is_null() || error == INVALID_HANDLE_VALUE {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

/// A media tool that lacks one of its libraries, as after an update that was
/// cut off, fails at once and is mended. Windows would first show a box about
/// the missing file, and Cliptera would wait behind it. The programs it
/// starts take this over.
#[cfg(windows)]
fn fail_without_a_box() {
    use windows_sys::Win32::System::Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS};
    // SAFETY: a plain call without pointers.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) };
}

const HELP: &str = "\
Clip videos, download media, record streams and edit them.

Usage: cliptera [FILE | LINK]

  FILE | LINK        opens this video, link or saved project (.cliptera)
  --prepare-tools    installs the media tools without opening the window
  --update-tools     updates them
  --version, --help

Set CLIPTERA_SYSTEM_TOOLS=1 to use the tools on PATH instead.";

fn run() -> AppResult<()> {
    let asked = |names: &[&str]| any_of(std::env::args_os().skip(1), names);
    if asked(&["--help", "-h"]) {
        println!("{HELP}");
        return Ok(());
    }
    if asked(&["--version", "-V"]) {
        println!("cliptera {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    logging::init()?;
    tracing::info!("Starting Cliptera {}", env!("CARGO_PKG_VERSION"));

    if asked(&["--verify-managed-library"]) {
        return managed_tools::verify_current_library().map_err(AppError::ToolSetup);
    }

    if asked(&["--background-tool-update"]) {
        return managed_tools::run_background_update().map_err(AppError::ToolSetup);
    }

    let force = asked(&["--update-tools"]);
    let prepare_only = force || asked(&["--prepare-tools"]);
    // Before any window opens: the desktop looks up the name and icon
    // to show for it then.
    #[cfg(target_os = "linux")]
    if !prepare_only {
        cliptera::infrastructure::desktop_entry::register();
    }
    let _managed_tools = if std::env::var_os("CLIPTERA_SYSTEM_TOOLS").is_some() {
        None
    } else {
        match prepare_tools(force, prepare_only)? {
            Tools::Ready(tools) => {
                tools.activate().map_err(AppError::ToolSetup)?;
                Some(tools)
            }
            // Cliptera waited for them, and runs with them already. This
            // process showed the loading screen meanwhile: what is left of
            // its window keeps answering the system until Cliptera ends.
            Tools::Started(tools, started) => {
                let started = ui::waiting::idle_until(started, Started::ended);
                let success = started.wait().map_err(AppError::ToolSetup)?;
                let update_due = tools.update_due;
                drop(tools);
                return closed(update_due, success);
            }
            Tools::Missing(error) if prepare_only => return Err(AppError::ToolSetup(error)),
            Tools::Missing(error) => {
                tracing::warn!("Automatic tool setup failed; trying system tools: {error}");
                None
            }
        }
    };
    if prepare_only {
        return Ok(());
    }

    if let Some(tools) = &_managed_tools {
        if let Some(success) = tools.launch_with_runtime().map_err(AppError::ToolSetup)? {
            // The app has exited: release the runtime and, if a daily check
            // was deferred at startup, run it now in the background.
            let update_due = tools.update_due;
            drop(_managed_tools);
            return closed(update_due, success);
        }
    }

    // Every start is clean: what earlier sessions left goes first.
    let settings = settings_store();
    let output = settings
        .load()
        .ok()
        .flatten()
        .and_then(|saved| saved.output.directory);
    let places = Places::for_user(output.as_deref());
    let edit_links = places.as_ref().map(|places| places.edit_media.clone());
    let session = places.map(Session::start);

    // Background work (ffprobe, yt-dlp, tool checks) runs here, never on the UI
    // thread. Two workers are plenty: jobs are process-bound, not CPU-bound.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("cliptera-bg")
        .enable_all()
        .build()
        .map_err(|err| AppError::Runtime(err.to_string()))?;
    let (background, service_events) = Background::new(runtime.handle().clone());
    // A missing or broken libmpv only disables playback; the reason is shown.
    // CLIPTERA_DISABLE_MPV=1 is a diagnostic/safe-mode switch for native
    // crashes: the rest of Cliptera can still run without embedded playback.
    let player = if std::env::var_os("CLIPTERA_DISABLE_MPV").is_some() {
        tracing::warn!("Embedded playback disabled by CLIPTERA_DISABLE_MPV");
        Err(cliptera::services::playback::PlaybackError::Unavailable(
            "disabled by CLIPTERA_DISABLE_MPV".into(),
        ))
    } else {
        MpvPlayer::new(background.sink()).map(|player| Box::new(player) as Box<dyn PlaybackBackend>)
    };
    // Each page that opens videos gets a player of its own once it needs one.
    let more_players = player.is_ok().then(|| background.sink());

    // Newer versions of Cliptera, from its GitHub releases. Files left by
    // an earlier update go first.
    let pending_install = PendingInstall::default();
    let updates = app_update::updates_dir().map(|dir| {
        app_update::clean_up(&dir);
        let installation = app_update::installation();
        match &installation {
            Some(installation) => tracing::info!("Updates install themselves: {installation:?}"),
            None => tracing::info!("Updates open their release page: not an installed Cliptera"),
        }
        UpdateService::new(
            Arc::new(GitHubUpdater::new(dir, installation)),
            background.clone(),
            pending_install.clone(),
        )
    });

    let mut controller = AppController::new(
        SettingsService::new(settings),
        ToolService::new(
            Box::new(PathLocator::from_env()),
            Arc::new(ProcessToolVerifier),
            background.clone(),
        ),
        MediaService::new(Arc::new(FfprobeProbe::default()), background.clone()),
        SourceService::new(Arc::new(YtDlpBackend::default()), background.clone()),
        player,
        RenderService::new(Arc::new(FfmpegRenderer), background.clone()),
        AutoEditService::new(Arc::new(AutoEdit), background.clone()),
        editor_parts(background.clone(), edit_links),
        Box::new(SystemDesktop::default()),
    );
    if session.as_ref().is_some_and(Session::decoder_crashed) {
        controller.decoder_crashed();
    }
    if _managed_tools.is_some() {
        controller.set_media_tools(MediaTools {
            newest_at: managed_tools::newest_at(),
        });
    }
    if let Some(sink) = more_players {
        controller.set_player_factory(Box::new(move || {
            MpvPlayer::new(sink.clone()).map(|player| Box::new(player) as Box<dyn PlaybackBackend>)
        }));
    }
    let pictures = background.sink();
    controller.set_thumbnails(Box::new(move || {
        MpvStills::new(pictures.clone()).map(|reader| Box::new(reader) as Box<dyn ThumbnailReader>)
    }));
    // Unsaved work an earlier Cliptera left is looked for, too.
    if let Some(store) = FileProjectStore::for_user() {
        controller.set_projects(ProjectService::new(Arc::new(store), background.clone()));
    }
    controller.set_director(director_parts(background.clone()));
    controller.set_cutout(CutoutService::new(Arc::new(Cutout::default()), background));
    if let Some(updates) = updates {
        controller.set_updates(updates);
    }
    let result = ui::App::new(controller, service_events).and_then(|app| {
        for action in opening_actions(std::env::args_os().skip(1)) {
            app.dispatch(action);
        }
        app.dispatch(Action::CheckForUpdates { automatic: true });
        // Started once the tools were updated: the loading screen shown
        // meanwhile goes when this window is shown.
        if let Some(tell) = managed_tools::shown_signal() {
            app.when_shown(tell);
        }
        signals::listen();
        app.run(signals::quit_asked)
    });

    // Child processes are spawned with kill-on-drop, so shutting the
    // runtime down also stops any ffprobe or yt-dlp still running.
    runtime.shutdown_timeout(Duration::from_secs(2));
    // Nothing the session used outlives it.
    if let Some(session) = session {
        session.end();
    }
    // A downloaded Windows installer replaces Cliptera now that it has
    // closed; a new Cliptera installed already (Linux) starts.
    match pending_install.take() {
        Some(Pending::Installer { installer, restart }) => {
            tracing::info!("Starting the update: {}", installer.display());
            if let Err(error) = app_update::start_installer(&installer, restart) {
                tracing::error!("Could not start the update: {error}");
            }
        }
        Some(Pending::Restart { program }) => {
            tracing::info!("Starting the new Cliptera: {}", program.display());
            if let Err(error) = app_update::start_program(&program) {
                tracing::error!("Could not start the new Cliptera: {error}");
            }
        }
        None => {}
    }
    result
}

/// The Cliptera run with the media tools has ended, and they are no longer
/// held: a daily update put off at its start runs now, in the background.
fn closed(update_due: bool, success: bool) -> AppResult<()> {
    // An installer replacing Cliptera needs its program file free.
    if update_due && !app_update::installing() {
        if let Err(error) = managed_tools::spawn_background_update() {
            tracing::warn!("Could not start the background tool update: {error}");
        }
    }
    if success {
        Ok(())
    } else {
        Err(AppError::Runtime("Application subprocess failed".into()))
    }
}

/// What became of the media tools.
enum Tools {
    /// Ready for Cliptera to start with.
    Ready(ManagedTools),
    /// Cliptera had to wait for them, and started with them meanwhile.
    Started(ManagedTools, Started),
    /// There are none: why.
    Missing(String),
}

impl From<Result<ManagedTools, String>> for Tools {
    fn from(prepared: Result<ManagedTools, String>) -> Self {
        prepared.map_or_else(Self::Missing, Self::Ready)
    }
}

/// Installs the media tools on the first start, showing that it does, and
/// makes them available.
fn prepare_tools(force: bool, prepare_only: bool) -> AppResult<Tools> {
    if prepare_only {
        return Ok(managed_tools::prepare(force, false).into());
    }
    if managed_tools::installed() {
        return match managed_tools::prepare_unless_busy() {
            Ok(Some(tools)) => Ok(Tools::Ready(tools)),
            Ok(None) => wait_for_tools(),
            Err(error) => Ok(Tools::Missing(error)),
        };
    }
    // In the language chosen, when the tools have to be set up again.
    let language = settings_store()
        .load()
        .ok()
        .flatten()
        .map(|saved| saved.language)
        .unwrap_or_default();
    match ui::setup::run(language, || managed_tools::prepare(false, true)) {
        // Continues as a process that has loaded nothing yet.
        Ok(Setup::Done(tools)) => {
            drop(tools);
            Err(restart())
        }
        Ok(Setup::Without(error)) => Ok(Tools::Missing(error)),
        Ok(Setup::Cancelled) => std::process::exit(0),
        Err(error) => {
            tracing::warn!("{error}");
            Ok(managed_tools::prepare(false, true).into())
        }
    }
}

/// Opened while its media tools are being updated, most often by the
/// Cliptera closed a moment ago, Cliptera can't start with them before that
/// is done. Its loading screen comes at once and says so, until Cliptera has
/// started with them and its window is shown.
fn wait_for_tools() -> AppResult<Tools> {
    tracing::info!("The media tools are being updated; Cliptera opens once they are ready");
    let saved = settings_store().load().ok().flatten().unwrap_or_default();
    let waited = ui::waiting::run(
        saved.language,
        saved.theme,
        || managed_tools::prepare(false, true),
        |tools: &ManagedTools| tools.start(true),
        Started::shown,
    );
    match waited {
        Ok(Waited::Opened(tools, started)) => Ok(Tools::Started(tools, started)),
        Ok(Waited::Closed) => std::process::exit(0),
        Ok(Waited::Failed(error)) => {
            tracing::warn!("The media tools aren't ready: {error}");
            // Continues as a process that has loaded nothing yet, which sets
            // them up again if it has to.
            Err(restart())
        }
        Err(error) => {
            // Without a window, it waits all the same.
            tracing::warn!("{error}");
            Ok(managed_tools::prepare(false, true).into())
        }
    }
}

/// Replaces this process with a new one, after a window of its own was
/// shown. Returns only if that fails.
fn restart() -> AppError {
    let mut command = match std::env::current_exe() {
        Ok(executable) => std::process::Command::new(executable),
        Err(error) => return AppError::Runtime(error.to_string()),
    };
    command.args(std::env::args_os().skip(1));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        AppError::Runtime(command.exec().to_string())
    }
    // Windows can't replace a process: this one waits for the new one to
    // end, as a terminal that started it expects. What is left of its window
    // keeps answering Windows meanwhile, which asks it before signing out.
    #[cfg(not(unix))]
    match command.spawn() {
        Ok(started) => {
            let mut started =
                ui::waiting::idle_until(started, |started| !matches!(started.try_wait(), Ok(None)));
            let code = started.wait().ok().and_then(|status| status.code());
            std::process::exit(code.unwrap_or(1))
        }
        Err(error) => AppError::Runtime(error.to_string()),
    }
}

/// Whether one of `names` is among `args`. The others may be anything: the
/// name of a file needn't be text.
fn any_of(mut args: impl Iterator<Item = OsString>, names: &[&str]) -> bool {
    args.any(|arg| names.iter().any(|name| arg == *name))
}

/// What `cliptera FILE` and `cliptera LINK` open.
fn opening_actions(args: impl Iterator<Item = OsString>) -> Vec<Action> {
    let Some(given) = args
        .into_iter()
        .find(|arg| !arg.to_string_lossy().starts_with('-') && !arg.is_empty())
    else {
        return Vec::new();
    };
    let text = given.to_string_lossy();
    if text.starts_with("http://") || text.starts_with("https://") {
        return vec![Action::UrlEdited(text.into_owned()), Action::ValidateUrl];
    }
    let path = match url::Url::parse(&text) {
        Ok(url) if url.scheme() == "file" => url.to_file_path().ok(),
        _ => None,
    }
    .unwrap_or_else(|| given.into());
    let path = std::path::absolute(&path).unwrap_or(path);
    vec![match is_project(&path) {
        true => Action::Project(ProjectAction::Open(path)),
        false => Action::OpenMedia(path),
    }]
}

fn director_parts(background: Background) -> DirectorParts {
    let sink = background.sink();
    DirectorParts::new(
        DirectorService::new(Arc::new(Director::default()), background),
        Box::new(move || {
            if std::env::var_os("CLIPTERA_DISABLE_MPV").is_some() {
                return Err(cliptera::services::playback::PlaybackError::Unavailable(
                    "disabled by CLIPTERA_DISABLE_MPV".into(),
                ));
            }
            Ok(Box::new(MpvPlayer::for_directing(sink.clone())?))
        }),
    )
}

/// Edit, which links to the files on its timeline in `links`.
fn editor_parts(background: Background, links: Option<PathBuf>) -> EditorParts {
    let keeper: Box<dyn MediaKeeper> = match links {
        Some(folder) => Box::new(LinkFolder::new(folder)),
        None => Box::new(KeepNothing),
    };
    let sink = background.sink();
    EditorParts::new(
        EditorService::new(Arc::new(Editor), background),
        keeper,
        Box::new(move || {
            if std::env::var_os("CLIPTERA_DISABLE_MPV").is_some() {
                return Err(cliptera::services::playback::PlaybackError::Unavailable(
                    "disabled by CLIPTERA_DISABLE_MPV".into(),
                ));
            }
            let music = MpvPlayer::for_music(sink.clone())
                .map_err(|err| tracing::warn!("Music cannot be previewed: {err}"))
                .ok()
                .map(|player| Box::new(player) as Box<dyn PlaybackBackend>);
            let layers = sink.clone();
            Ok(EditPlayers {
                preview: Box::new(MpvPlayer::for_editing(sink.clone())?),
                music,
                layer: Some(Box::new(move || {
                    MpvPlayer::for_layer(layers.clone())
                        .map(|player| Box::new(player) as Box<dyn PlaybackBackend>)
                })),
            })
        }),
    )
}

fn settings_store() -> Box<dyn SettingsStore> {
    match JsonSettingsStore::default_location() {
        Some(store) => Box::new(store),
        None => {
            tracing::warn!(
                target: "cliptera::settings",
                "No per-user config directory available; settings will not persist"
            );
            Box::new(MemorySettingsStore::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actions(args: &[&str]) -> Vec<Action> {
        opening_actions(args.iter().map(OsString::from))
    }

    #[test]
    fn files_and_links_can_be_opened_from_outside() {
        assert_eq!(actions(&[]), []);
        assert_eq!(actions(&["--update-tools", ""]), []);
        assert_eq!(
            actions(&["https://kick.com/someone"]),
            [
                Action::UrlEdited("https://kick.com/someone".into()),
                Action::ValidateUrl
            ]
        );
        #[cfg(unix)]
        {
            let open = |path: &str| [Action::OpenMedia(path.into())];
            assert_eq!(actions(&["/v/a b.mp4"]), open("/v/a b.mp4"));
            assert_eq!(actions(&["file:///v/a%20b.mp4"]), open("/v/a b.mp4"));
            let here = std::env::current_dir().unwrap().join("a:b.mp4");
            assert_eq!(actions(&["a:b.mp4"]), open(here.to_str().unwrap()));
            // A project is opened, not imported.
            assert_eq!(
                actions(&["/v/film.cliptera"]),
                [Action::Project(ProjectAction::Open(
                    "/v/film.cliptera".into()
                ))]
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_file_whose_name_is_not_text_opens_too() {
        use std::os::unix::ffi::OsStringExt;
        let name = || OsString::from_vec(b"/v/caf\xe9.mp4".to_vec());
        assert!(!any_of([name()].into_iter(), &["--help", "-h"]));
        assert!(any_of([name(), "-h".into()].into_iter(), &["--help", "-h"]));
        let opened = opening_actions([name()].into_iter());
        assert_eq!(opened, [Action::OpenMedia(name().into())]);
    }
}
