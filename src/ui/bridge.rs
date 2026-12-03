//! Wires the Slint window to the application controller.
//!
//! Flow: Slint callback → [`Action`] → [`AppController::dispatch`] →
//! [`Update`] → only the affected Slint properties are refreshed.
//!
//! Background work (ffprobe, yt-dlp, tool checks) runs on the Tokio runtime and
//! reports [`ServiceEvent`]s over a channel. An event pump on the UI thread
//! drains that channel and dispatches each event as [`Action::Service`], so
//! the controller and all Slint properties are only ever touched from the
//! UI thread. Shared ownership here is therefore plain `Rc`/`RefCell`.

mod edit;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use slint::winit_030::{winit, EventResult, WinitWindowAccessor};
use slint::{
    CloseRequestResponse, ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer,
    Timer, TimerMode, VecModel,
};

use super::generated::{
    AppModeKind, AppWindow, EditUi, LogRow, Metrics, SubtitleLineView, Theme, UiState,
};
use super::{convert, dialogs};
use crate::app::state::{RemoteStatus, Typed, STUDIO_RANGE_SECONDS};
use crate::app::{Action, AppController, Update};
use crate::domain::{Timecode, WindowSettings};
use crate::error::{AppError, AppResult};
use crate::infrastructure::logging::LogReceiver;
use crate::services::background::ServiceEvents;
use crate::services::playback::VideoFrame;

/// How often log entries and background results are moved into the UI.
/// Draining an empty channel is a non-blocking check, so this is cheap.
const PUMP_INTERVAL: Duration = Duration::from_millis(50);

const QUIT_INTERVAL: Duration = Duration::from_millis(250);

/// How many times (100 ms apart) to wait for the native window before
/// concluding that drag and drop is unavailable.
const DROP_SUPPORT_ATTEMPTS: u32 = 50;

struct Bridge {
    window: slint::Weak<AppWindow>,
    controller: RefCell<AppController>,
    log_rows: Rc<VecModel<LogRow>>,
    /// Auto Cut's subtitle lines, changed row by row so the line being
    /// corrected keeps the focus.
    subtitle_lines: Rc<VecModel<SubtitleLineView>>,
    edit: edit::EditModels,
    /// Guards against stacking several open dialogs.
    dialog_open: Cell<bool>,
    /// Files from the current drop gesture; winit reports one event per file.
    pending_drops: RefCell<Vec<PathBuf>>,
    /// The user wants to close the window while something is running.
    quit_asked: Cell<bool>,
    /// The window is in front.
    focused: Cell<bool>,
    home: Option<PathBuf>,
}

/// The main window, connected to the application.
pub struct App {
    window: AppWindow,
    bridge: Rc<Bridge>,
    /// Moves background results into the UI for as long as the app lives.
    _pump: Timer,
}

impl App {
    /// Shows the main window and runs the event loop until it is closed, or
    /// `quit_asked` (looked at a few times a second) says to end.
    pub fn run(self, quit_asked: fn() -> bool) -> AppResult<()> {
        tracing::info!("Cliptera {} ready", env!("CARGO_PKG_VERSION"));
        let watch = Timer::default();
        watch.start(TimerMode::Repeated, QUIT_INTERVAL, {
            let bridge = self.bridge.clone();
            move || {
                if quit_asked() {
                    tracing::info!("Asked to close");
                    bridge.close_window();
                }
            }
        });
        self.window
            .run()
            .map_err(|err| AppError::Ui(err.to_string()))
    }

    pub fn window(&self) -> &AppWindow {
        &self.window
    }

    /// Does what the user would have done in the window, such as opening a
    /// file named on the command line.
    pub fn dispatch(&self, action: Action) {
        self.bridge.dispatch(action);
    }

    /// Looks at the application's state.
    pub fn with_state<R>(&self, look: impl FnOnce(&crate::app::AppState) -> R) -> R {
        look(self.bridge.controller.borrow().state())
    }
}

impl Drop for App {
    /// Callbacks keep the bridge alive, so the players are released explicitly.
    fn drop(&mut self) {
        self.bridge.controller.borrow_mut().shutdown();
    }
}

impl App {
    /// Creates the main window without showing it.
    pub fn new(
        controller: AppController,
        logs: LogReceiver,
        events: ServiceEvents,
    ) -> AppResult<Self> {
        // Ties the window to its entry in the applications menu. There is no
        // such thing on every platform.
        let _ = slint::set_xdg_app_id("cliptera");
        let window = AppWindow::new().map_err(|err| AppError::Ui(err.to_string()))?;
        let bridge = connect(&window, controller);
        let pump = Timer::default();
        pump.start(TimerMode::Repeated, PUMP_INTERVAL, {
            let bridge = bridge.clone();
            move || {
                for event in events.drain() {
                    bridge.dispatch(Action::Service(event));
                }
                for event in logs.drain() {
                    bridge.dispatch(Action::AppendLog(event));
                }
            }
        });
        Ok(Self {
            window,
            bridge,
            _pump: pump,
        })
    }
}

fn connect(window: &AppWindow, controller: AppController) -> Rc<Bridge> {
    let bridge = Rc::new(Bridge {
        window: window.as_weak(),
        controller: RefCell::new(controller),
        log_rows: Rc::new(VecModel::default()),
        subtitle_lines: Rc::new(VecModel::default()),
        edit: edit::EditModels::default(),
        dialog_open: Cell::new(false),
        pending_drops: RefCell::new(Vec::new()),
        quit_asked: Cell::new(false),
        focused: Cell::new(true),
        home: directories::UserDirs::new().map(|dirs| dirs.home_dir().to_path_buf()),
    });

    let state = window.global::<UiState>();
    state.set_version(crate::domain::feedback::version_label(env!("CARGO_PKG_VERSION")).into());
    state.set_feedback_address(crate::domain::feedback::ADDRESS.into());
    state.set_settings_location(bridge.controller.borrow().settings_location().into());
    state.set_log(ModelRc::from(bridge.log_rows.clone()));
    state.set_auto_lines(ModelRc::from(bridge.subtitle_lines.clone()));

    state.set_username_prompt(!bridge.controller.borrow().state().settings.username_asked);

    bridge.sync_settings(window);
    bridge.sync_update(window);
    bridge.sync_capabilities(window);
    bridge.sync_mode(window);
    bridge.sync_sources(window);
    bridge.sync_output_name(window);
    bridge.sync_status(window);
    bridge.sync_playback(window);
    bridge.sync_studio(window);
    bridge.sync_render(window);
    bridge.sync_auto(window);
    bridge.sync_shell(window);
    bridge.connect_callbacks(window);
    bridge.connect_shell(window);
    bridge.restore_window(window);
    bridge.connect_edit(window);
    bridge.sync_edit(window, true);
    bridge.connect_file_drops(window);
    bridge.controller.borrow_mut().set_frame_sink(frame_sink(
        window.as_weak(),
        |window, image, aspect| {
            let ui = window.global::<UiState>();
            ui.set_video_frame(image);
            ui.set_has_frame(true);
            ui.set_video_aspect(aspect);
        },
    ));
    bridge
        .controller
        .borrow_mut()
        .set_edit_frame_sink(frame_sink(window.as_weak(), |window, image, _| {
            let ui = window.global::<EditUi>();
            ui.set_frame(image);
            // A late frame of a timeline just emptied stays hidden.
            ui.set_has_frame(ui.get_total() > 0.0 && ui.get_preview_text().is_empty());
        }));
    bridge
}

/// Hands frames from the player's render thread to the UI thread. Only the
/// newest frame is kept; frames the UI had no time to show are dropped.
fn frame_sink(
    window: slint::Weak<AppWindow>,
    show: fn(&AppWindow, Image, f32),
) -> crate::services::playback::FrameSink {
    let latest: Arc<Mutex<Option<VideoFrame>>> = Arc::default();
    let scheduled = Arc::new(AtomicBool::new(false));
    Box::new(move |frame| {
        *latest.lock().unwrap_or_else(|p| p.into_inner()) = Some(frame);
        if scheduled.swap(true, Ordering::AcqRel) {
            return;
        }
        let (latest, scheduled) = (latest.clone(), scheduled.clone());
        let _ = window.upgrade_in_event_loop(move |window| {
            scheduled.store(false, Ordering::Release);
            let Some(frame) = latest.lock().unwrap_or_else(|p| p.into_inner()).take() else {
                return;
            };
            let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                &frame.rgba,
                frame.width,
                frame.height,
            );
            let aspect = frame.width as f32 / frame.height.max(1) as f32;
            show(&window, Image::from_rgba8(buffer), aspect);
        });
    })
}

impl Bridge {
    fn connect_callbacks(self: &Rc<Self>, window: &AppWindow) {
        let state = window.global::<UiState>();

        let bridge = self.clone();
        state.on_stop_recording(move || bridge.dispatch(Action::StopRecording));
        let bridge = self.clone();
        state.on_cancel_live_clip(move || bridge.dispatch(Action::CancelLiveClip));

        let bridge = self.clone();
        state.on_set_theme(move |mode| {
            bridge.dispatch(Action::SetTheme(convert::theme_from_ui(mode)))
        });

        let bridge = self.clone();
        state.on_set_username(move |name| bridge.dispatch(Action::SetUsername(name.to_string())));

        let bridge = self.clone();
        state.on_skip_username(move || bridge.dispatch(Action::SkipUsername));

        let bridge = self.clone();
        state.on_set_render_mode(move |mode| {
            bridge.dispatch(Action::SetDefaultRenderMode(convert::render_mode_from_ui(
                mode,
            )))
        });

        let bridge = self.clone();
        state.on_set_video_quality(move |quality| {
            bridge.dispatch(Action::SetVideoQuality(convert::video_quality_from_ui(
                quality,
            )))
        });

        let bridge = self.clone();
        state.on_set_audio_only(move |enabled| bridge.dispatch(Action::SetAudioOnly(enabled)));

        let bridge = self.clone();
        state.on_set_vertical_output(move |enabled| bridge.dispatch(Action::SetVertical(enabled)));

        let bridge = self.clone();
        state.on_refresh_tools(move || bridge.dispatch(Action::RefreshTools));

        let bridge = self.clone();
        state.on_log_text(move || {
            let controller = bridge.controller.borrow();
            let lines = controller.state().log.iter().map(ToString::to_string);
            lines.collect::<Vec<_>>().join("\n").into()
        });

        let bridge = self.clone();
        state.on_clear_log(move || bridge.dispatch(Action::ClearLog));

        let bridge = self.clone();
        state.on_open_media(move || bridge.show_open_dialog());

        let bridge = self.clone();
        state
            .on_set_mode(move |mode| bridge.dispatch(Action::SetMode(convert::mode_from_ui(mode))));

        let bridge = self.clone();
        state.on_url_edited(move |text| bridge.dispatch(Action::UrlEdited(text.to_string())));

        let bridge = self.clone();
        state.on_validate_url(move || bridge.dispatch(Action::ValidateUrl));

        let bridge = self.clone();
        state.on_clear_source(move || bridge.dispatch(Action::ClearSource));
        let bridge = self.clone();
        state.on_record_link(move || bridge.dispatch(Action::RecordLink));

        let bridge = self.clone();
        state.on_refresh_live(move || bridge.dispatch(Action::RefreshLive));

        let bridge = self.clone();
        state.on_start_download(move || bridge.dispatch(Action::StartDownload));

        let bridge = self.clone();
        state.on_start_recording(move || bridge.dispatch(Action::StartRecording));

        let bridge = self.clone();
        state.on_cancel_online_operation(move || bridge.dispatch(Action::CancelOnlineOperation));

        let bridge = self.clone();
        state.on_set_studio_crop(move |x, y, width, height| {
            bridge.dispatch(Action::SetStudioCrop {
                x,
                y,
                width,
                height,
            })
        });

        let bridge = self.clone();
        state.on_capture_crop_still(move || bridge.capture_crop_still());

        let weak = window.as_weak();
        state.on_crop_editor_closed(move || {
            if let Some(window) = weak.upgrade() {
                window.global::<UiState>().set_crop_still(Image::default());
            }
        });

        let weak = window.as_weak();
        state.on_snap_crop(move |x, y, width, height| {
            let still = weak
                .upgrade()
                .and_then(|window| window.global::<UiState>().get_crop_still().to_rgba8());
            convert::snap_crop(still.as_ref(), (x, y, width, height))
        });

        let bridge = self.clone();
        state.on_step_studio_range(move |longer| bridge.dispatch(Action::StepStudioRange(longer)));

        let bridge = self.clone();
        state.on_save_studio_clip(move || bridge.dispatch(Action::SaveStudioClip));

        let bridge = self.clone();
        state.on_output_name_edited(move |text| {
            bridge.dispatch(Action::OutputNameEdited(text.to_string()))
        });

        let bridge = self.clone();
        state.on_choose_output_directory(move || bridge.show_folder_dialog());

        let bridge = self.clone();
        state.on_reset_output_directory(move || bridge.dispatch(Action::SetOutputDirectory(None)));

        let bridge = self.clone();
        state.on_send_feedback(move || bridge.dispatch(Action::SendFeedback));

        let bridge = self.clone();
        state.on_check_for_updates(move || {
            bridge.dispatch(Action::CheckForUpdates { automatic: false })
        });

        let bridge = self.clone();
        state.on_install_update(move || bridge.dispatch(Action::InstallUpdate));

        let bridge = self.clone();
        state.on_dismiss_update(move || bridge.dispatch(Action::DismissUpdate));

        let bridge = self.clone();
        state.on_restart_to_update(move || {
            bridge.dispatch(Action::RestartToUpdate);
            if bridge.controller.borrow().update_pending() {
                bridge.ask_to_close();
            }
        });

        let bridge = self.clone();
        state.on_show_release_notes(move || bridge.dispatch(Action::ShowReleaseNotes));

        let bridge = self.clone();
        state.on_set_automatic_updates(move |on| bridge.dispatch(Action::SetAutomaticUpdates(on)));

        let bridge = self.clone();
        state.on_toggle_play(move || bridge.dispatch(Action::TogglePlay));

        let bridge = self.clone();
        state.on_seek(move |fraction| {
            let duration = bridge.controller.borrow().state().playback.duration;
            if let Some(duration) = duration {
                let seconds = duration.as_secs_f64() * f64::from(fraction.clamp(0.0, 1.0));
                if let Ok(position) = Timecode::from_secs_f64(seconds) {
                    bridge.dispatch(Action::SeekTo(position));
                }
            }
        });

        let bridge = self.clone();
        state.on_set_volume(move |volume| bridge.dispatch(Action::SetVolume(volume)));

        let bridge = self.clone();
        state.on_toggle_mute(move || bridge.dispatch(Action::ToggleMute));

        let bridge = self.clone();
        state.on_seek_timeline(move |fraction| bridge.dispatch(Action::SeekFraction(fraction)));

        let bridge = self.clone();
        state.on_set_selection_start(move |fraction| {
            bridge.dispatch(Action::SetSelectionStartFraction(fraction))
        });

        let bridge = self.clone();
        state.on_set_selection_end(move |fraction| {
            bridge.dispatch(Action::SetSelectionEndFraction(fraction))
        });

        let bridge = self.clone();
        state.on_selection_start_edited(move |text| {
            bridge.dispatch(Action::SelectionStartEdited(text.to_string()))
        });

        let bridge = self.clone();
        state.on_selection_end_edited(move |text| {
            bridge.dispatch(Action::SelectionEndEdited(text.to_string()))
        });

        let bridge = self.clone();
        state.on_seek_by(move |seconds| bridge.dispatch(Action::SeekBy(f64::from(seconds))));

        let bridge = self.clone();
        state.on_open_recent(move |target| bridge.dispatch(Action::OpenRecent(target.into())));

        let bridge = self.clone();
        state.on_forget_recent(move || bridge.dispatch(Action::ForgetRecent));

        let bridge = self.clone();
        state.on_retry_preview(move || bridge.dispatch(Action::RetryPreview));

        let bridge = self.clone();
        state.on_selection_typed(move |text, start| {
            bridge.dispatch(Action::SelectionTyped {
                text: text.to_string(),
                start,
            })
        });

        let bridge = self.clone();
        state.on_selection_field_left(move |start| {
            bridge.dispatch(Action::SelectionFieldLeft { start })
        });

        let bridge = self.clone();
        state.on_mark_selection_start(move || bridge.dispatch(Action::MarkSelectionStart));

        let bridge = self.clone();
        state.on_mark_selection_end(move || bridge.dispatch(Action::MarkSelectionEnd));

        let bridge = self.clone();
        state.on_cancel_recording(move || bridge.dispatch(Action::CancelRecording));

        state.on_sanitize_time(|text| convert::sanitize_time_input(&text).into());

        let bridge = self.clone();
        state.on_clip_last(move |text| bridge.dispatch(Action::ClipLast(text.to_string())));

        let bridge = self.clone();
        state.on_play_selection(move || bridge.dispatch(Action::PlaySelection));

        let bridge = self.clone();
        state.on_start_clip(move || bridge.dispatch(Action::StartClip));

        let bridge = self.clone();
        state.on_cancel_clip(move || bridge.dispatch(Action::CancelClip));

        self.connect_auto_edit(&state);
    }

    fn connect_auto_edit(self: &Rc<Self>, state: &UiState) {
        use crate::domain::{
            AutoEditSettings, CaptionStyle, ClipLayout, CutMode, SubtitleLanguage,
        };

        // Changes one Auto Cut choice; out-of-range indices are ignored.
        let edit = |change: fn(&mut AutoEditSettings, usize) -> Option<()>| {
            let bridge = self.clone();
            move |value: i32| {
                let mut settings = bridge.controller.borrow().state().settings.auto_edit;
                let changed = usize::try_from(value)
                    .ok()
                    .and_then(|value| change(&mut settings, value));
                if changed.is_some() {
                    bridge.dispatch(Action::SetAutoEditSettings(settings));
                }
            }
        };
        state.on_auto_set_cut(edit(|s, i| {
            s.cut = *CutMode::ALL.get(i)?;
            Some(())
        }));
        let bridge = self.clone();
        state.on_auto_part_edited(move |text| {
            bridge.dispatch(Action::SetPartLength(text.to_string()));
        });
        state.on_auto_set_layout(edit(|s, i| {
            s.layout = *ClipLayout::ALL.get(i)?;
            Some(())
        }));
        state.on_auto_set_subtitles(edit(|s, i| {
            s.subtitles = i == 1;
            Some(())
        }));
        state.on_auto_set_captions(edit(|s, i| {
            s.captions = *CaptionStyle::ALL.get(i)?;
            Some(())
        }));
        state.on_auto_set_language(edit(|s, i| {
            s.language = *SubtitleLanguage::ALL.get(i)?;
            Some(())
        }));
        let normalize = edit(|s, on| {
            s.normalize_audio = on == 1;
            Some(())
        });
        state.on_auto_set_normalize(move |on| normalize(i32::from(on)));

        let send = |action: Action| {
            let bridge = self.clone();
            move || bridge.dispatch(action.clone())
        };
        state.on_auto_start(send(Action::StartAutoEdit));
        state.on_auto_cancel(send(Action::CancelAutoEdit));
        state.on_auto_install(send(Action::InstallSpeech));
        state.on_auto_write(send(Action::WriteSubtitles));
        let bridge = self.clone();
        state.on_auto_correct(move |line, text| {
            if let Ok(line) = usize::try_from(line) {
                bridge.dispatch(Action::CorrectSubtitle {
                    line,
                    text: text.to_string(),
                });
            }
        });
        let bridge = self.clone();
        state.on_auto_real_text_edited(move |text| {
            bridge.dispatch(Action::SetRealText(text.to_string()))
        });
    }

    /// Notices, the file manager and closing the window.
    fn connect_shell(self: &Rc<Self>, window: &AppWindow) {
        let state = window.global::<UiState>();

        let bridge = self.clone();
        state.on_show_in_folder(move |path| {
            bridge.dispatch(Action::ShowInFolder(PathBuf::from(path.as_str())))
        });

        let bridge = self.clone();
        state.on_show_notice_in_folder(move || {
            let path = bridge
                .controller
                .borrow()
                .state()
                .notice
                .as_ref()
                .and_then(|notice| notice.path.clone());
            if let Some(path) = path {
                bridge.dispatch(Action::ShowInFolder(path));
            }
        });

        let bridge = self.clone();
        state.on_dismiss_notice(move || bridge.dispatch(Action::DismissNotice));

        let bridge = self.clone();
        state.on_quit_save(move || bridge.dispatch(Action::SaveAndQuit));

        let bridge = self.clone();
        state.on_quit_now(move || bridge.close_window());

        let bridge = self.clone();
        state.on_quit_cancel(move || {
            bridge.quit_asked.set(false);
            bridge.dispatch(Action::StayOpen);
        });

        let bridge = self.clone();
        window.window().on_close_requested(move || {
            let unfinished = bridge.controller.borrow().state().unfinished().is_some();
            if !unfinished {
                bridge.remember_window();
                return CloseRequestResponse::HideWindow;
            }
            bridge.quit_asked.set(true);
            if let Some(window) = bridge.window.upgrade() {
                bridge.sync_shell(&window);
            }
            CloseRequestResponse::KeepWindowShown
        });
    }

    /// Closes the window as its close button does: at once, or after asking
    /// about work that closing would interrupt.
    fn ask_to_close(&self) {
        if self.controller.borrow().state().unfinished().is_none() {
            self.close_window();
            return;
        }
        self.quit_asked.set(true);
        if let Some(window) = self.window.upgrade() {
            self.sync_shell(&window);
        }
    }

    /// Keeps how the window looks for the next time.
    fn remember_window(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let metrics = window.global::<Metrics>();
        let shown = window.window();
        let free = !shown.is_maximized() && !shown.is_fullscreen() && !shown.is_minimized();
        let kept = self.controller.borrow().state().settings.window;
        let size = shown.size().to_logical(shown.scale_factor());
        let remembered = WindowSettings {
            size: match free {
                true => Some((size.width, size.height)),
                false => kept.size,
            },
            maximized: shown.is_maximized(),
            terminal: metrics.get_terminal_open(),
            terminal_height: metrics.get_terminal_size(),
            ..kept
        };
        self.controller
            .borrow_mut()
            .dispatch(Action::RememberWindow(remembered));
    }

    /// Brings back how the window looked the last time.
    fn restore_window(&self, window: &AppWindow) {
        let kept = self.controller.borrow().state().settings.window;
        let metrics = window.global::<Metrics>();
        metrics.set_terminal_open(kept.terminal);
        metrics.set_terminal_size(kept.terminal_height);
        if let Some((width, height)) = kept.size {
            window
                .window()
                .set_size(slint::LogicalSize::new(width, height));
        }
        if kept.maximized {
            window.window().set_maximized(true);
        }
    }

    fn close_window(&self) {
        self.remember_window();
        if let Some(window) = self.window.upgrade() {
            if let Err(error) = window.hide() {
                tracing::error!("Could not close the window: {error}");
            }
        }
    }

    /// Shows the native folder picker for the output location.
    fn show_folder_dialog(self: &Rc<Self>) {
        if self.dialog_open.replace(true) {
            return;
        }
        let bridge = self.clone();
        let start_dir = self
            .controller
            .borrow()
            .state()
            .settings
            .output
            .directory
            .clone();
        let spawned = slint::spawn_local(async move {
            let picked = match bridge.window.upgrade() {
                Some(window) => dialogs::pick_folder(window.window(), start_dir.as_deref()).await,
                None => None,
            };
            bridge.dialog_open.set(false);
            match picked {
                Some(dir) => bridge.dispatch(Action::SetOutputDirectory(Some(dir))),
                None => tracing::debug!("Folder dialog cancelled"),
            }
        });
        if let Err(err) = spawned {
            self.dialog_open.set(false);
            tracing::error!("Could not show the folder dialog: {err}");
        }
    }

    /// Shows the native open dialog without blocking the event loop, then
    /// dispatches the chosen path. The dialog only returns a path; opening
    /// and inspecting it is the controller's job.
    fn show_open_dialog(self: &Rc<Self>) {
        if self.dialog_open.replace(true) {
            return;
        }
        let bridge = self.clone();
        let start_dir = self
            .controller
            .borrow()
            .state()
            .media
            .path()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf());
        let spawned = slint::spawn_local(async move {
            let picked = match bridge.window.upgrade() {
                Some(window) => dialogs::pick_video(window.window(), start_dir.as_deref()).await,
                None => None,
            };
            bridge.dialog_open.set(false);
            match picked {
                Some(path) => bridge.dispatch(Action::OpenMedia(path)),
                None => tracing::debug!("Open dialog cancelled"),
            }
        });
        if let Err(err) = spawned {
            self.dialog_open.set(false);
            tracing::error!("Could not show the open dialog: {err}");
        }
    }

    /// Receives files dropped from the OS file manager. Slint 1.18 only
    /// delivers these through winit's window events.
    fn connect_file_drops(self: &Rc<Self>, window: &AppWindow) {
        // A no-op unless the window is backed by winit.
        let bridge = self.clone();
        window.window().on_winit_window_event(move |_, event| {
            match event {
                winit::event::WindowEvent::HoveredFile(_) => bridge.set_drop_active(true),
                winit::event::WindowEvent::HoveredFileCancelled => bridge.set_drop_active(false),
                winit::event::WindowEvent::DroppedFile(path) => bridge.queue_drop(path.clone()),
                winit::event::WindowEvent::Focused(focused) => bridge.focused.set(*focused),
                _ => {}
            }
            EventResult::Propagate
        });
        self.detect_drop_support(DROP_SUPPORT_ATTEMPTS);
    }

    /// Advertises dropping only once the native window exists and can
    /// deliver drops, so the UI never shows a drop target that can't work.
    /// winit 0.30 implements file drops on X11 and Windows, but not on
    /// Wayland.
    fn detect_drop_support(self: &Rc<Self>, attempts_left: u32) {
        let bridge = self.clone();
        Timer::single_shot(Duration::from_millis(100), move || {
            let Some(window) = bridge.window.upgrade() else {
                return;
            };
            let on_wayland = window.window().with_winit_window(|w| {
                use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
                matches!(
                    w.window_handle().map(|h| h.as_raw()),
                    Ok(RawWindowHandle::Wayland(_))
                )
            });
            match on_wayland {
                Some(false) => {
                    window.global::<UiState>().set_drop_supported(true);
                    tracing::debug!("Drag and drop enabled");
                }
                Some(true) => tracing::info!(
                    "Drag and drop is not supported on Wayland by this windowing backend; \
                     use Open video instead"
                ),
                // The native window isn't created yet; try again shortly.
                None if attempts_left > 1 => bridge.detect_drop_support(attempts_left - 1),
                None => tracing::info!("Drag and drop is unavailable with this windowing backend"),
            }
        });
    }

    /// Takes a full-resolution picture and opens the webcam editor with it.
    fn capture_crop_still(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let weak = self.window.clone();
        let sink = Box::new(move |frame: Option<VideoFrame>| {
            let _ = weak.upgrade_in_event_loop(move |window| {
                let ui = window.global::<UiState>();
                let Some(frame) = frame else {
                    ui.set_crop_error("Could not take a picture of the stream".into());
                    return;
                };
                // The source may have closed, or the user moved on, meanwhile.
                if !ui.get_has_frame() || ui.get_mode() != AppModeKind::Studio {
                    return;
                }
                ui.set_crop_still(Image::from_rgba8(
                    SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                        &frame.rgba,
                        frame.width,
                        frame.height,
                    ),
                ));
                ui.set_crop_still_width(frame.width as f32);
                ui.set_crop_still_height(frame.height as f32);
                ui.set_crop_editor_open(true);
            });
        });
        let error = match self.controller.borrow_mut().capture_frame(sink) {
            Ok(()) => String::new(),
            Err(err) => {
                tracing::warn!("Could not take a picture of the stream: {err}");
                "Could not take a picture of the stream".to_owned()
            }
        };
        window.global::<UiState>().set_crop_error(error.into());
    }

    fn set_drop_active(&self, active: bool) {
        if let Some(window) = self.window.upgrade() {
            window.global::<UiState>().set_drop_active(active);
        }
    }

    /// Collects the files of one drop gesture and dispatches them together
    /// once winit has delivered them all (they arrive as consecutive events).
    fn queue_drop(self: &Rc<Self>, path: PathBuf) {
        self.set_drop_active(false);
        let first = {
            let mut pending = self.pending_drops.borrow_mut();
            pending.push(path);
            pending.len() == 1
        };
        if first {
            let bridge = self.clone();
            Timer::single_shot(Duration::ZERO, move || {
                let paths = std::mem::take(&mut *bridge.pending_drops.borrow_mut());
                if !paths.is_empty() {
                    bridge.dispatch(Action::OpenDroppedFiles(paths));
                }
            });
        }
    }

    fn dispatch(&self, action: Action) {
        let notices = self.controller.borrow().state().notice_count;
        let update = self.controller.borrow_mut().dispatch(action);
        if !self.focused.get() && self.controller.borrow().state().notice_count != notices {
            self.controller.borrow().notify_desktop();
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        match update {
            Update::Nothing => {}
            Update::Settings => {
                self.sync_settings(&window);
                self.sync_sources(&window);
                self.sync_playback(&window);
                self.sync_studio(&window);
                self.sync_render(&window);
            }
            Update::Tools => {
                // Tool availability still drives backend capabilities and
                // status, but individual tool names are no longer rendered
                // in the application header.
                self.sync_sources(&window);
                self.sync_render(&window);
            }
            Update::Media | Update::Source | Update::AllSources => {
                self.sync_sources(&window);
                self.sync_output_name(&window);
                self.sync_playback(&window);
                self.sync_studio(&window);
                self.sync_render(&window);
            }
            Update::Playback => {
                self.sync_playback(&window);
                self.sync_timeline(&window);
                self.sync_studio(&window);
            }
            Update::Selection => {
                self.sync_timeline(&window);
                self.sync_playback(&window);
                self.sync_studio(&window);
                self.sync_render(&window);
            }
            Update::Auto => {
                self.sync_timeline(&window);
                self.sync_render(&window);
                self.sync_sources(&window);
            }
            // Synced below, by what changed.
            Update::Edit | Update::EditPosition | Update::Notice => {}
            Update::AppUpdate => self.sync_update(&window),
            Update::RestartForUpdate => {
                self.sync_update(&window);
                self.ask_to_close();
            }
            Update::Render => {
                self.sync_render(&window);
                self.sync_studio(&window);
            }
            // Also what a video opened from Settings brings to Clip.
            Update::Mode => {
                self.sync_mode(&window);
                self.sync_render(&window);
                self.sync_sources(&window);
                self.sync_output_name(&window);
                self.sync_playback(&window);
                // Each page has its own source and selection.
                self.sync_timeline(&window);
                self.sync_studio(&window);
            }
            Update::OutputName => self.sync_output_name(&window),
            Update::LogAppended { evicted } => self.append_log_row(&window, evicted),
            Update::LogCleared => {
                self.log_rows.clear();
                window.global::<UiState>().set_log_count(0);
            }
        }
        if !matches!(update, Update::LogAppended { .. } | Update::LogCleared) {
            self.sync_status(&window);
            self.sync_capabilities(&window);
            self.sync_auto(&window);
            self.sync_edit(&window, true);
            self.sync_shell(&window);
        }
    }

    /// What is shown around every page: its dock, the marks on the tabs,
    /// notices and the question before closing.
    fn sync_shell(&self, window: &AppWindow) {
        let quit = {
            let controller = self.controller.borrow();
            let state = controller.state();
            let ui = window.global::<UiState>();
            ui.set_dock(convert::dock_view(state));
            ui.set_work(convert::work_view(state));
            ui.set_notice(convert::notice_view(state));
            ui.set_notice_count(state.notice_count as i32);
            let unfinished = state.unfinished();
            if unfinished.is_none() {
                self.quit_asked.set(false);
            }
            ui.set_quit(convert::quit_view(
                unfinished.as_ref().filter(|_| self.quit_asked.get()),
                state.quit_when_saved,
            ));
            state.quit_when_saved && !state.recording.is_running()
        };
        if quit {
            self.close_window();
        }
    }

    fn sync_capabilities(&self, window: &AppWindow) {
        use crate::app::state::AppMode;
        let controller = self.controller.borrow();
        let state = controller.state();
        let ui = window.global::<UiState>();
        let transfer = matches!(state.mode, AppMode::Download | AppMode::Record);
        let audio_only = transfer && state.settings.download.audio_only;
        // The preview is loaded again for another quality.
        ui.set_player_busy(state.live_copying);
        ui.set_quality_enabled(!state.live_copying && !audio_only);
        ui.set_audio_enabled(transfer);
        ui.set_vertical_enabled(!audio_only);
    }

    fn sync_update(&self, window: &AppWindow) {
        let controller = self.controller.borrow();
        window
            .global::<UiState>()
            .set_app_update(convert::update_view(
                controller.state(),
                controller.update_package(),
            ));
    }

    fn sync_settings(&self, window: &AppWindow) {
        let controller = self.controller.borrow();
        let settings = &controller.state().settings;
        let theme = convert::theme_to_ui(settings.theme);

        let state = window.global::<UiState>();
        state.set_theme_mode(theme);
        state.set_username(settings.username.as_str().into());
        state.set_render_mode(convert::render_mode_to_ui(settings.output.default_mode));
        state.set_video_quality(convert::video_quality_to_ui(settings.download.quality));
        state.set_video_quality_index(convert::video_quality_index(settings.download.quality));
        state.set_audio_only(settings.download.audio_only);
        state.set_vertical_output(settings.download.vertical);
        state.set_output_directory(
            settings
                .output
                .directory
                .as_ref()
                .map(|dir| convert::short_path(dir, self.home.as_deref()))
                .unwrap_or_default()
                .into(),
        );
        window.global::<Theme>().invoke_apply(theme);
    }

    fn sync_mode(&self, window: &AppWindow) {
        let mode = self.controller.borrow().state().mode;
        window
            .global::<UiState>()
            .set_mode(convert::mode_to_ui(mode));
    }

    /// URL status line, source card, local media details and clip range.
    fn sync_sources(&self, window: &AppWindow) {
        let controller = self.controller.borrow();
        let state = controller.state();
        let ui = window.global::<UiState>();

        let url = convert::url_presentation(state);
        ui.set_url_text(state.url.text.as_str().into());
        ui.set_url_status(url.kind);
        ui.set_url_platform(url.platform);
        ui.set_url_status_text(url.text.into());
        ui.set_can_validate(url.can_validate && !state.live_copying);
        ui.set_validating(url.validating);

        ui.set_media(
            state
                .loaded_media()
                .map(convert::media_view)
                .unwrap_or_default(),
        );
        ui.set_source(convert::source_view(state));
        let recents = match state.active_source() {
            Some(_) if state.mode != crate::app::state::AppMode::Auto => Vec::new(),
            _ => convert::recent_views(state, self.home.as_deref()),
        };
        if ui.get_recents().iter().ne(recents.iter().cloned()) {
            ui.set_recents(ModelRc::new(VecModel::from(recents)));
        }
        self.sync_timeline(window);

        let remote = match &state.remote {
            RemoteStatus::Ready(source) => Some(source.as_ref()),
            _ => None,
        };
        ui.set_online_busy(state.downloading());
        use crate::services::tools::ToolKind;
        let ready = [ToolKind::YtDlp, ToolKind::Ffmpeg, ToolKind::Ffprobe]
            .iter()
            .all(|k| state.tool(*k).is_some_and(|t| t.is_available()));
        ui.set_can_download(
            remote.is_some_and(|s| !s.metadata.is_live()) && !state.downloading() && ready,
        );
        // A recording only blocks starting a second recording; downloads,
        // clips and source changes stay available.
        ui.set_can_record(
            remote.is_some_and(|s| s.metadata.is_live()) && !state.recording.is_running() && ready,
        );
        ui.set_recording_stopping(state.recording_stopping);
        ui.set_recording_busy(state.recording.is_running());
        ui.set_recording_status(convert::recording_status(state).into());
        ui.set_download_notice(
            state
                .download_notice
                .as_deref()
                .filter(|_| remote.is_some_and(|s| s.metadata.is_live()))
                .unwrap_or_default()
                .into(),
        );
    }

    fn sync_playback(&self, window: &AppWindow) {
        let controller = self.controller.borrow();
        let state = controller.state();
        let ui = window.global::<UiState>();
        ui.set_playback(convert::playback_view(&state.playback));
        ui.set_preview_text(convert::preview_text(state));

        ui.set_preview_error(state.preview_error.clone().unwrap_or_default().into());

        ui.set_live_clip_saving(state.saving_live());
        ui.set_live_cancelling(state.live_cancelling);

        if !state.playback.has_media() {
            // Never show the previous file's last frame for a new one.
            ui.set_has_frame(false);
            ui.set_crop_editor_open(false);
        }
    }

    fn sync_studio(&self, window: &AppWindow) {
        let controller = self.controller.borrow();
        let state = controller.state();
        let ui = window.global::<UiState>();

        let crop = state.settings.studio_crop;
        ui.set_studio_crop_x(crop.x);
        ui.set_studio_crop_y(crop.y);
        ui.set_studio_crop_width(crop.width);
        ui.set_studio_crop_height(crop.height);

        let live_ready = matches!(
            &state.remote,
            RemoteStatus::Ready(source) if source.metadata.is_live()
        );
        ui.set_can_save_studio_clip(state.can_save_studio());
        let seconds = state.studio_seconds();
        ui.set_studio_range_text(crate::app::controller::recent_label(seconds).into());
        ui.set_studio_range_first(state.studio_range == 0);
        ui.set_studio_range_last(state.studio_range + 1 >= STUDIO_RANGE_SECONDS.len());
        ui.set_studio_range_note(
            convert::studio_range_note(seconds, live_ready, state.playback.live_bounds()).into(),
        );
    }

    fn sync_auto(&self, window: &AppWindow) {
        let controller = self.controller.borrow();
        let state = controller.state();
        let auto = &state.auto;
        let ui = window.global::<UiState>();
        // Only when the app changed it (another video was opened): set on
        // every key, it would move the cursor.
        if ui.get_auto_real_text() != auto.real_text.as_str() {
            ui.set_auto_real_text(auto.real_text.as_str().into());
        }
        ui.set_auto_options(convert::auto_options(&state.settings.auto_edit));
        let length = convert::part_length(state.settings.auto_edit.part_seconds);
        ui.set_auto_part_text(auto.part_text.clone().unwrap_or(length).into());
        ui.set_auto_part_invalid(auto.part_text.is_some());
        ui.set_auto_busy(auto.task.is_some());
        ui.set_auto_can_start(state.loaded_media().is_some() && auto.task.is_none());
        ui.set_auto_can_cancel(auto.task.is_some());
        ui.set_auto_speech_ready(auto.speech_ready);
        ui.set_auto_setup_size(auto.speech_setup.size.as_str().into());
        ui.set_auto_hint(convert::auto_hint(state).into());
        let (check, lines) = convert::subtitle_check(state);
        ui.set_auto_check(check);
        edit::update(&self.subtitle_lines, lines);
        let kept = auto.transcript.as_ref();
        let note = kept.and_then(|kept| kept.paste_note.clone());
        ui.set_auto_paste_note(note.unwrap_or_default().into());
        ui.set_auto_can_write(
            auto.task.is_none()
                && auto.speech_ready
                && state.loaded_media().is_some_and(|media| media.has_audio()),
        );
    }

    fn sync_timeline(&self, window: &AppWindow) {
        let controller = self.controller.borrow();
        let state = controller.state();
        let source = state.active_source();
        let ui = window.global::<UiState>();
        ui.set_selection_notice(state.selection_notice.clone().unwrap_or_default().into());
        ui.set_start_invalid(state.typed_start != Typed::Selected);
        ui.set_end_invalid(state.typed_end != Typed::Selected);
        ui.set_selection_settled(state.selection_settled as i32);
        ui.set_timeline(convert::timeline_view(
            source.as_ref(),
            state.selection,
            state.playback.position,
            state.playback.live_bounds(),
        ));
    }

    fn sync_render(&self, window: &AppWindow) {
        let controller = self.controller.borrow();
        let state = controller.state();
        let ui = window.global::<UiState>();
        ui.set_render(convert::render_view(state));
    }

    fn sync_output_name(&self, window: &AppWindow) {
        let controller = self.controller.borrow();
        let (placeholder, error) = convert::output_name_presentation(controller.state());
        let ui = window.global::<UiState>();
        ui.set_output_name(controller.state().output_name.as_str().into());
        ui.set_output_name_placeholder(placeholder);
        ui.set_output_name_error(error);
    }

    fn sync_status(&self, window: &AppWindow) {
        let controller = self.controller.borrow();
        let ui = window.global::<UiState>();
        ui.set_status(convert::status_view(&controller.state().system_status()));
    }

    fn append_log_row(&self, window: &AppWindow, evicted: bool) {
        let controller = self.controller.borrow();
        let Some(event) = controller.state().log.iter().last() else {
            return;
        };
        if evicted && self.log_rows.row_count() > 0 {
            self.log_rows.remove(0);
        }
        self.log_rows.push(convert::log_row(event));
        window
            .global::<UiState>()
            .set_log_count(self.log_rows.row_count() as i32);
    }
}
