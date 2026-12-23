//! Runs the whole application in this process: the real window, bridge,
//! controller, FFmpeg and libmpv, on Slint's testing backend. There is no
//! display, no sound, and nothing outside a temporary folder is touched.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cliptera::app::{AppController, AppState, DirectorParts, EditPlayers, EditorParts};
use cliptera::domain::settings::OutputSettings;
use cliptera::domain::Settings;
use cliptera::infrastructure::auto_edit::AutoEdit;
use cliptera::infrastructure::cutout::Cutout;
use cliptera::infrastructure::director::Director;
use cliptera::infrastructure::editor::{Editor, LinkFolder};
use cliptera::infrastructure::ffmpeg::FfmpegRenderer;
use cliptera::infrastructure::ffprobe::FfprobeProbe;
use cliptera::infrastructure::logging;
use cliptera::infrastructure::mpv::{MpvPlayer, MpvStills};
use cliptera::infrastructure::projects::FileProjectStore;
use cliptera::infrastructure::settings_store::JsonSettingsStore;
use cliptera::infrastructure::tool_locator::PathLocator;
use cliptera::infrastructure::tool_verifier::ProcessToolVerifier;
use cliptera::infrastructure::ytdlp::{YtDlp, YtDlpBackend};
use cliptera::services::auto_edit::AutoEditService;
use cliptera::services::background::{Background, BoxFuture};
use cliptera::services::cutout::CutoutService;
use cliptera::services::desktop::NoDesktop;
use cliptera::services::director::DirectorService;
use cliptera::services::editor::EditorService;
use cliptera::services::media::MediaService;
use cliptera::services::playback::PlaybackBackend;
use cliptera::services::project::ProjectService;
use cliptera::services::render::RenderService;
use cliptera::services::settings::{SettingsService, SettingsStore};
use cliptera::services::source::SourceService;
use cliptera::services::thumbnails::ThumbnailReader;
use cliptera::services::tools::{ExecutableLocator, ToolKind, ToolService, ToolVerifier};
use cliptera::ui::{App, UiState};
use i_slint_backend_testing::{
    AccessibleRole, ElementHandle, TestingBackend, TestingBackendOptions,
};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition};

pub struct Rig {
    pub app: App,
    pub dir: tempfile::TempDir,
    /// Lets the tools be checked; see [`HeldChecks`].
    checks: tokio::sync::watch::Sender<bool>,
    _runtime: tokio::runtime::Runtime,
}

/// Checks the tools only once [`Rig::ready`] lets it: the loading screen,
/// which goes as soon as they are checked, stays until then.
struct HeldChecks(tokio::sync::watch::Receiver<bool>);

impl ToolVerifier for HeldChecks {
    fn verify(&self, kind: ToolKind, path: &Path) -> BoxFuture<Result<String, String>> {
        let check = ProcessToolVerifier.verify(kind, path);
        let mut held = self.0.clone();
        Box::pin(async move {
            // An error only once the rig is gone.
            let _ = held.wait_for(|let_go| *let_go).await;
            check.await
        })
    }
}

/// Everything logged, as Cliptera prints it, and the errors not looked at yet.
static LOG: Mutex<String> = Mutex::new(String::new());
static ERRORS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Cliptera's log on stderr, as the app prints it, and into [`LOG`] and
/// [`ERRORS`].
fn capture_log() {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    use tracing_subscriber::{fmt, Layer};
    tracing_subscriber::registry()
        .with(logging::filter())
        .with(
            fmt::layer()
                .with_writer(std::io::stderr)
                .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr())),
        )
        .with(
            fmt::layer()
                .with_ansi(false)
                .with_writer(|| Captured(false)),
        )
        .with(
            fmt::layer()
                .with_ansi(false)
                .with_writer(|| Captured(true))
                .with_filter(tracing::level_filters::LevelFilter::ERROR),
        )
        .init();
}

/// Takes one event at a time, written whole: into [`ERRORS`] if it says so,
/// else into [`LOG`].
struct Captured(bool);

impl std::io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let text = String::from_utf8_lossy(bytes);
        if self.0 {
            ERRORS.lock().unwrap().push(text.trim_end().to_owned());
        } else {
            LOG.lock().unwrap().push_str(&text);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Whether FFmpeg with libx264, ffprobe, yt-dlp and libmpv are there.
fn available() -> bool {
    let runs = |program: &str, arg: &str| {
        std::process::Command::new(program)
            .arg(arg)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    let encoder = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("libx264"));
    let yt_dlp = PathLocator::from_env().locate("yt-dlp", None);
    let available = encoder
        && runs("ffprobe", "-version")
        && yt_dlp.is_some_and(|tool| {
            let mut command = YtDlp::new(tool).version_command().to_command();
            command.output().is_ok_and(|o| o.status.success())
        });
    assert!(
        available || std::env::var_os("CLIPTERA_REQUIRE_FFMPEG").is_none(),
        "FFmpeg with libx264, ffprobe and yt-dlp required"
    );
    available
}

impl Rig {
    /// `None` when a tool is missing. Call once per process. `tools` comes
    /// first on the search path; `prepare` may change the saved settings.
    /// The window is ready to use.
    pub fn new(tools: Option<&Path>, prepare: impl FnOnce(&Path, &mut Settings)) -> Option<Self> {
        let rig = Self::open(tools, prepare)?;
        rig.ready();
        Some(rig)
    }

    /// As [`Self::new`], but returns as soon as the window is shown, behind
    /// its loading screen.
    pub fn open(tools: Option<&Path>, prepare: impl FnOnce(&Path, &mut Settings)) -> Option<Self> {
        std::env::set_var("CLIPTERA_AUDIO_OUTPUT", "null");
        if !available() {
            eprintln!("Skipping: media tools are missing");
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("out")).unwrap();
        // Online media is kept on disk here, not in the user's cache folder.
        std::env::set_var("CLIPTERA_CACHE_DIR", dir.path().join("cache"));
        let mut settings = Settings {
            output: OutputSettings {
                directory: Some(dir.path().join("out")),
                ..Default::default()
            },
            ..Default::default()
        };
        prepare(dir.path(), &mut settings);
        let store = JsonSettingsStore::new(dir.path().join("settings.json"));
        store.save(&settings).unwrap();

        slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        })))
        .unwrap();
        capture_log();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (background, events) = Background::new(runtime.handle().clone());
        let player = match MpvPlayer::new(background.sink()) {
            Ok(player) => Box::new(player) as Box<dyn PlaybackBackend>,
            Err(error) => {
                assert!(
                    std::env::var_os("CLIPTERA_REQUIRE_MPV").is_none(),
                    "{error}"
                );
                eprintln!("Skipping: {error}");
                return None;
            }
        };
        let search = std::env::join_paths(tools.map(Path::to_path_buf).into_iter().chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        let sink = background.sink();
        let background_sink = background.sink();
        let cutouts = background.clone();
        let directing = background.clone();
        let projects = background.clone();
        let (checks, held) = tokio::sync::watch::channel(false);
        let controller = AppController::new(
            SettingsService::new(Box::new(store)),
            ToolService::new(
                Box::new(PathLocator::with_search_path(search)),
                Arc::new(HeldChecks(held)),
                background.clone(),
            ),
            MediaService::new(Arc::new(FfprobeProbe::default()), background.clone()),
            SourceService::new(Arc::new(YtDlpBackend::default()), background.clone()),
            Ok(player),
            RenderService::new(Arc::new(FfmpegRenderer), background.clone()),
            AutoEditService::new(Arc::new(AutoEdit), background.clone()),
            EditorParts::new(
                EditorService::new(Arc::new(Editor), background),
                Box::new(LinkFolder::new(dir.path().join("edit_media"))),
                Box::new(move || {
                    let layers = sink.clone();
                    Ok(EditPlayers {
                        preview: Box::new(MpvPlayer::for_editing(sink.clone())?),
                        music: Some(Box::new(MpvPlayer::for_music(sink.clone())?)),
                        layer: Some(Box::new(move || {
                            MpvPlayer::for_layer(layers.clone())
                                .map(|player| Box::new(player) as Box<dyn PlaybackBackend>)
                        })),
                    })
                }),
            ),
            Box::new(NoDesktop),
        );
        let mut controller = controller;
        controller.set_cutout(CutoutService::new(Arc::new(Cutout::default()), cutouts));
        // Shared by the Clipteras of one test, each a process of its own.
        let data = std::env::var_os("CLIPTERA_TEST_DATA").map(PathBuf::from);
        let data = data.unwrap_or_else(|| dir.path().join("data"));
        controller.set_projects(ProjectService::new(
            Arc::new(FileProjectStore::new(data)),
            projects,
        ));
        // The models installed by hand for tests; none are downloaded.
        let models = std::env::var_os("CLIPTERA_DIRECTOR_MODELS").map(PathBuf::from);
        let models = models.unwrap_or_else(|| dir.path().join("models"));
        let analyses = dir.path().join("analyses");
        let preview = background_sink.clone();
        controller.set_director(DirectorParts::new(
            DirectorService::new(
                Arc::new(Director::in_folders(Some(models), Some(analyses))),
                directing,
            ),
            Box::new(move || Ok(Box::new(MpvPlayer::for_directing(preview.clone())?))),
        ));
        let more = background_sink.clone();
        controller.set_player_factory(Box::new(move || {
            MpvPlayer::new(more.clone()).map(|player| Box::new(player) as Box<dyn PlaybackBackend>)
        }));
        let pictures = background_sink.clone();
        controller.set_thumbnails(Box::new(move || {
            MpvStills::new(pictures.clone())
                .map(|reader| Box::new(reader) as Box<dyn ThumbnailReader>)
        }));
        let app = App::new(controller, events).unwrap();
        app.window().show().unwrap();
        let rig = Self {
            app,
            dir,
            checks,
            _runtime: runtime,
        };
        assert!(rig.loading(), "Cliptera opens behind its loading screen");
        rig.resize(1280.0, 800.0);
        Some(rig)
    }

    /// Waits for the tools to be checked and the loading screen to go.
    pub fn ready(&self) {
        self.checks.send_replace(true);
        self.wait("the tools to be checked", |s| {
            [ToolKind::Ffmpeg, ToolKind::Ffprobe, ToolKind::YtDlp]
                .iter()
                .all(|k| s.tool(*k).is_some_and(|t| t.is_available()))
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        while self.loading() {
            assert!(Instant::now() < deadline, "the loading screen stayed");
            self.pump(Duration::from_millis(30));
        }
    }

    /// The loading screen covers the window.
    pub fn loading(&self) -> bool {
        self.app.window().global::<UiState>().get_loading().shown
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub fn resize(&self, width: f32, height: f32) {
        let window = self.app.window().window();
        window.set_size(slint::LogicalSize::new(width, height));
        self.pump(Duration::from_millis(30));
    }

    /// Lets the event loop run.
    pub fn pump(&self, duration: Duration) {
        slint::Timer::single_shot(duration, || slint::quit_event_loop().unwrap());
        slint::run_event_loop_until_quit().unwrap();
    }

    pub fn wait(&self, what: &str, done: impl Fn(&AppState) -> bool) {
        self.wait_for(Duration::from_secs(60), what, done);
    }

    pub fn wait_for(&self, limit: Duration, what: &str, done: impl Fn(&AppState) -> bool) {
        let deadline = Instant::now() + limit;
        while !self.app.with_state(&done) {
            if Instant::now() >= deadline {
                self.shot("timed-out");
                panic!("waited too long for {what}\n{}", self.log());
            }
            self.pump(Duration::from_millis(30));
        }
        self.pump(Duration::from_millis(60));
    }

    /// Everything logged so far.
    pub fn log(&self) -> String {
        LOG.lock().unwrap().clone()
    }

    /// Errors logged since the last call.
    pub fn errors(&self) -> Vec<String> {
        std::mem::take(&mut *ERRORS.lock().unwrap())
    }

    pub fn find_all(&self, label: &str, role: AccessibleRole) -> Vec<ElementHandle> {
        ElementHandle::find_by_accessible_label(self.app.window(), label)
            .filter(|e| e.accessible_role() == Some(role))
            .collect()
    }

    pub fn find(&self, label: &str, role: AccessibleRole) -> ElementHandle {
        match self.find_all(label, role).into_iter().next() {
            Some(element) => element,
            None => {
                self.shot("not-found");
                panic!("no {role:?} labelled {label:?}")
            }
        }
    }

    pub fn id(&self, id: &str) -> Option<ElementHandle> {
        ElementHandle::find_by_element_id(self.app.window(), id).next()
    }

    pub fn enabled(&self, label: &str) -> bool {
        self.find(label, AccessibleRole::Button)
            .accessible_enabled()
            == Some(true)
    }

    pub fn middle(&self, element: &ElementHandle) -> LogicalPosition {
        let (p, s) = (element.absolute_position(), element.size());
        LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0)
    }

    /// A real click: the pointer has to reach the element.
    pub fn click_at(&self, at: LogicalPosition) {
        let button = PointerEventButton::Left;
        self.event(WindowEvent::PointerMoved { position: at });
        self.event(WindowEvent::PointerPressed {
            position: at,
            button,
        });
        self.event(WindowEvent::PointerReleased {
            position: at,
            button,
        });
        self.pump(Duration::from_millis(80));
    }

    /// A right-click, which opens what is there's menu.
    #[allow(dead_code)]
    pub fn right_click_at(&self, at: LogicalPosition) {
        let button = PointerEventButton::Right;
        self.event(WindowEvent::PointerMoved { position: at });
        self.event(WindowEvent::PointerPressed {
            position: at,
            button,
        });
        self.event(WindowEvent::PointerReleased {
            position: at,
            button,
        });
        self.pump(Duration::from_millis(80));
    }

    /// Chooses an entry of the menu open: a submenu's, too, once it is open.
    #[allow(dead_code)]
    pub fn menu(&self, title: &str) {
        // The open menu is drawn last: the page may show the same words.
        let entry = ElementHandle::find_by_accessible_label(self.app.window(), title)
            .filter(|e| e.accessible_role() == Some(AccessibleRole::Text) && e.size().width > 0.0)
            .last()
            .unwrap_or_else(|| {
                self.shot("no-menu-entry");
                panic!("no menu entry {title:?}")
            });
        // Where it is in its menu, not in the window.
        entry.mock_single_click(PointerEventButton::Left);
        self.pump(Duration::from_millis(80));
    }

    pub fn click_element(&self, element: &ElementHandle) {
        self.click_at(self.middle(element));
    }

    pub fn click(&self, label: &str) {
        self.click_element(&self.find(label, AccessibleRole::Button));
    }

    pub fn tab(&self, label: &str) {
        self.click_element(&self.find(label, AccessibleRole::Tab));
    }

    pub fn drag(&self, from: LogicalPosition, to: LogicalPosition) {
        let button = PointerEventButton::Left;
        self.event(WindowEvent::PointerMoved { position: from });
        self.event(WindowEvent::PointerPressed {
            position: from,
            button,
        });
        for n in 1..=6 {
            let t = n as f32 / 6.0;
            self.event(WindowEvent::PointerMoved {
                position: LogicalPosition::new(
                    from.x + (to.x - from.x) * t,
                    from.y + (to.y - from.y) * t,
                ),
            });
            self.pump(Duration::from_millis(15));
        }
        self.event(WindowEvent::PointerReleased {
            position: to,
            button,
        });
        self.pump(Duration::from_millis(80));
    }

    /// Clicks the window's close button. Whether it closed.
    pub fn close(&self) -> bool {
        self.event(WindowEvent::CloseRequested);
        !self.visible()
    }

    pub fn visible(&self) -> bool {
        self.app.window().window().is_visible()
    }

    pub fn event(&self, event: WindowEvent) {
        self.app.window().window().dispatch_event(event);
    }

    pub fn type_text(&self, text: &str) {
        for c in text.chars() {
            let text: slint::SharedString = c.to_string().into();
            self.event(WindowEvent::KeyPressed { text: text.clone() });
            self.event(WindowEvent::KeyReleased { text });
        }
        self.pump(Duration::from_millis(60));
    }

    /// Replaces what a text field holds.
    pub fn fill(&self, label: &str, text: &str) {
        self.click_element(&self.find(label, AccessibleRole::TextInput));
        self.ctrl("a");
        self.type_text(text);
    }

    /// What a text field shows.
    pub fn value(&self, label: &str) -> String {
        let field = self.find(label, AccessibleRole::TextInput);
        field.accessible_value().unwrap_or_default().to_string()
    }

    pub fn key(&self, key: slint::platform::Key) {
        self.type_text(&slint::SharedString::from(key));
    }

    pub fn ctrl(&self, key: &str) {
        let control: slint::SharedString = slint::platform::Key::Control.into();
        self.event(WindowEvent::KeyPressed {
            text: control.clone(),
        });
        self.type_text(key);
        self.event(WindowEvent::KeyReleased { text: control });
    }

    /// Writes a picture of the window when `CLIPTERA_UI_CAPTURE_DIR` is set.
    pub fn shot(&self, name: &str) {
        use std::io::Write;
        let Some(dir) = std::env::var_os("CLIPTERA_UI_CAPTURE_DIR") else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let picture = self.app.window().window().take_snapshot().unwrap();
        let path = Path::new(&dir).join(format!("{name}.ppm"));
        let mut file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        write!(file, "P6\n{} {}\n255\n", picture.width(), picture.height()).unwrap();
        for pixel in picture.as_slice() {
            file.write_all(&[pixel.r, pixel.g, pixel.b]).unwrap();
        }
    }

    /// Chooses `from`..`to` seconds of the open source on the Clip Range, as
    /// dragging its handles does.
    pub fn choose(&self, from: f64, to: f64) {
        use cliptera::app::Action;
        let length = self
            .app
            .with_state(|s| s.active_source().and_then(|source| source.duration()))
            .expect("a source with a length")
            .as_secs_f64();
        self.app.dispatch(Action::ResetSelection);
        self.app
            .dispatch(Action::SetSelectionStartFraction((from / length) as f32));
        self.app
            .dispatch(Action::SetSelectionEndFraction((to / length) as f32));
    }

    pub fn saved(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.path("out"))
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        names.sort();
        names
    }
}

/// Size, frame rate and length of a video.
pub fn facts(path: &Path) -> ((u32, u32), String, f64) {
    let read = |entries: &str| {
        let output = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", "v:0", "-of", "csv=p=0"])
            .args(["-show_entries", entries])
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let stream = read("stream=width,height,r_frame_rate");
    let parts: Vec<&str> = stream.trim_end_matches(',').split(',').collect();
    (
        (parts[0].parse().unwrap(), parts[1].parse().unwrap()),
        parts[2].to_owned(),
        read("format=duration").parse().unwrap(),
    )
}

/// A video with a picture that changes and a tone, made with FFmpeg.
pub fn video(path: &Path, picture: &str, seconds: u32) {
    let result = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("{picture},format=yuv420p"))
        .args(["-f", "lavfi", "-i", "sine=440:sample_rate=48000"])
        .args(["-t", &seconds.to_string()])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "30"])
        .args(["-c:a", "aac"])
        .arg(path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
