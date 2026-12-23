//! Edit: a small editor over its own preview player, so the source open on
//! the other pages (and a live stream's recent footage) stays untouched.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::*;
use crate::app::editor::{
    Drag, EditAction, EditParam, EditorState, Picking, Place, Selected, MAX_UNDO, ZOOM,
};
use crate::domain::editor::{
    clean_text, AssetKind, BlurBox, Copied, EditClip, EditProject, Id, Layer, Music, TextItem,
    LAST_MOMENT, MAX_FADE, MAX_VOLUME, MIN_LENGTH, MUSIC_FADE, TEXT_COLORS, TEXT_SIZE,
};
use crate::domain::media::{has_audio_extension, has_image_extension};
use crate::domain::timing::{Grip, Pull, Timed};
use crate::domain::StudioCrop;
use crate::services::editor::{
    export_name, part_name, EditorEvent, EditorService, ExportRequest, ImportRequest, MediaKeeper,
    PicturesRequest, ThumbsRequest, MAX_THUMBS,
};
use crate::services::playback::SequenceCut;

/// Saved at once by one operation; more would bury everything else.
const MAX_SAVED: usize = 50;
/// Positions reported shortly after a seek may still be the old ones.
const SEEK_TOLERANCE: f64 = 0.4;
const SEEK_TIMEOUT: Duration = Duration::from_millis(1500);

/// What is dragged on the timeline snaps to what is this near on the screen.
const SNAP_PIXELS: f64 = 8.0;
/// So far past the hook a moment still joins it, however closely the timeline
/// is looked at.
const HOOK_PIXELS: f64 = 48.0;

/// The preview of the pictures and the music under them.
pub struct EditPlayers {
    pub preview: Box<dyn PlaybackBackend>,
    pub music: Option<Box<dyn PlaybackBackend>>,
    /// Makes a player for each video on top of the video.
    pub layer: Option<LayerPlayerFactory>,
}

pub type EditPlayersFactory = Box<dyn FnMut() -> Result<EditPlayers, PlaybackError>>;
pub type LayerPlayerFactory = Box<dyn FnMut() -> Result<Box<dyn PlaybackBackend>, PlaybackError>>;
/// Where the frames of the video on top with this id go.
pub type LayerSinks = Box<dyn Fn(Id) -> FrameSink>;

/// Keeps checking whether a video on top still plays in step after this.
const LAYER_SETTLE: Duration = Duration::from_millis(800);
/// Further apart than this, a video on top is put back in step.
const LAYER_DRIFT: f64 = 0.25;

/// The player of one video on top of the video.
struct LayerPlayer {
    player: Box<dyn PlaybackBackend>,
    path: PathBuf,
    /// Where it was last sent while still, in its file's time.
    at: Option<f64>,
    playing: bool,
    gain: f64,
    /// When it was last sent somewhere while playing.
    sent: Option<Instant>,
    /// What last went wrong, said once: it is synced at every frame.
    error: Option<String>,
}

impl LayerPlayer {
    /// Plays from `at` (its file's time), or stands still there, heard at
    /// `gain`.
    fn follow(&mut self, play: bool, at: f64, gain: f64) -> Result<(), PlaybackError> {
        let seek = |player: &mut Box<dyn PlaybackBackend>, at: f64| {
            Timecode::from_secs_f64(at.max(0.0))
                .map_err(|e| PlaybackError::Backend(e.to_string()))
                .and_then(|time| player.seek(time))
        };
        if gain != self.gain {
            self.player.set_gain(gain)?;
            self.gain = gain;
        }
        if play {
            if !self.playing {
                seek(&mut self.player, at)?;
                self.player.play()?;
                self.playing = true;
                self.at = None;
                self.sent = Some(Instant::now());
                return Ok(());
            }
            // Back in step if it drifted, once the last move has settled.
            let settled = self.sent.is_none_or(|sent| sent.elapsed() > LAYER_SETTLE);
            let drift = self
                .player
                .standing()
                .is_some_and(|s| (s.position.as_secs_f64() - at).abs() > LAYER_DRIFT);
            if settled && drift {
                seek(&mut self.player, at)?;
                self.sent = Some(Instant::now());
            }
            return Ok(());
        }
        if self.playing {
            self.player.pause()?;
            self.playing = false;
            self.at = None;
        }
        if self.at.is_none_or(|was| (was - at).abs() > 1e-4) {
            seek(&mut self.player, at)?;
            self.at = Some(at);
        }
        Ok(())
    }
}

/// What the preview player was last told.
#[derive(Debug, Clone, PartialEq)]
struct Applied {
    speed: f64,
    gain: f64,
    filter: String,
    music_gain: f64,
}

impl Default for Applied {
    /// Nothing yet: no real value equals these.
    fn default() -> Self {
        Self {
            speed: -1.0,
            gain: -1.0,
            filter: String::new(),
            music_gain: -1.0,
        }
    }
}

/// Edits of one value in a row are one undo step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tag {
    Text(Id),
}

pub struct EditorParts {
    service: EditorService,
    pub(super) keeper: Box<dyn MediaKeeper>,
    factory: EditPlayersFactory,
    /// Created when Edit is first opened.
    players: Option<EditPlayers>,
    sink: Option<FrameSink>,
    sequence: Vec<SequenceCut>,
    applied: Applied,
    /// Sequence time the preview was last sent to, until it gets there.
    expected: Option<(f64, Instant)>,
    music: Option<PathBuf>,
    last_error: Option<String>,
    tag: Option<Tag>,
    /// What to know about the running export once it is saved.
    note: Option<String>,
    /// The videos on top, each with its own player.
    layers: BTreeMap<Id, LayerPlayer>,
    layer_sinks: Option<LayerSinks>,
    /// Pictures whose frames were asked for.
    pictures_asked: BTreeSet<Id>,
    /// Edit was left while its preview played: it plays on, sound only.
    hidden: bool,
    /// Paused because another page's video began to play: it plays again
    /// when Edit is back.
    resume: bool,
    /// The timeline had blurs at its last change: the window keeps the
    /// preview's frames for them.
    blurs: bool,
}

impl EditorParts {
    pub fn new(
        service: EditorService,
        keeper: Box<dyn MediaKeeper>,
        factory: EditPlayersFactory,
    ) -> Self {
        Self {
            service,
            keeper,
            factory,
            players: None,
            sink: None,
            sequence: Vec::new(),
            applied: Applied::default(),
            expected: None,
            music: None,
            last_error: None,
            tag: None,
            note: None,
            layers: BTreeMap::new(),
            layer_sinks: None,
            pictures_asked: BTreeSet::new(),
            hidden: false,
            resume: false,
            blurs: false,
        }
    }

    /// There is a preview.
    pub(super) fn has_players(&self) -> bool {
        self.players.is_some()
    }

    /// Reads a file for Edit.
    pub(super) fn import(&mut self, request: ImportRequest) {
        self.service.import(request);
    }

    /// Another project is shown: nothing asked for the last one is waited
    /// for.
    pub(super) fn forget(&mut self) {
        self.tag = None;
        self.expected = None;
        self.pictures_asked.clear();
    }

    /// The frames of picture `id` have to be read again.
    pub(super) fn ask_pictures_again(&mut self, id: Id) {
        self.pictures_asked.remove(&id);
    }

    pub(super) fn shutdown(&mut self) {
        self.service.shutdown();
        self.layers.clear();
        self.players = None;
    }

    /// For the preview, once it exists; it is given the choice when made.
    pub(super) fn set_hardware_decoding(&mut self, on: bool) {
        if let Some(players) = &mut self.players {
            players.preview.set_hardware_decoding(on);
        }
        for layer in self.layers.values_mut() {
            layer.player.set_hardware_decoding(on);
        }
    }
}

impl AppController {
    /// Where Edit's preview sends its frames.
    pub fn set_edit_frame_sink(&mut self, sink: FrameSink) {
        match &mut self.editor.players {
            Some(players) => players.preview.set_frame_sink(sink),
            None => self.editor.sink = Some(sink),
        }
    }

    /// Where the frames of the videos on top go, each by its id.
    pub fn set_edit_layer_sinks(&mut self, sinks: LayerSinks) {
        self.editor.layer_sinks = Some(sinks);
    }

    pub(super) fn on_edit_action(&mut self, action: EditAction) -> Update {
        if self.state.edit.drag.is_some() && !keeps_drag(&action) {
            // Undone while it is dragged, only the drag is.
            if matches!(action, EditAction::Undo | EditAction::Redo) {
                return self.cancel_drag();
            }
            self.let_go();
        }
        // Anything else done ends the typing in a text's box.
        let stopped = match self.state.edit.typing {
            Some(id) if !keeps_typing(&action, id) => self.stop_typing(),
            _ => Update::Nothing,
        };
        let update = self.do_edit_action(action);
        // What is dragged on the picture may just have been deleted.
        let lost = self.drop_lost_selection();
        match update {
            Update::Nothing | Update::EditPosition if lost || stopped != Update::Nothing => {
                Update::Edit
            }
            update => update,
        }
    }

    fn do_edit_action(&mut self, action: EditAction) -> Update {
        use EditAction as A;
        match action {
            A::AddFiles(paths) => self.add_files(paths),
            A::OpenFiles(paths) => self.open_files(paths),
            A::AddLayers(paths) => {
                if self.state.edit.project.timeline.clips.is_empty() {
                    return self.edit_error("Put a video on the timeline first");
                }
                self.state.edit.failed = false;
                self.state.edit.status.clear();
                for path in paths {
                    self.import(path, Place::Layer);
                }
                self.edit_changed()
            }
            A::PlaceLayer(id) => self.place(id, Place::Layer),
            A::AddMusic(path) => {
                self.import(path, Place::Music);
                self.edit_changed()
            }
            A::Place(id) => self.place(id, Place::Append),
            A::RemoveAsset(id) => self.forget_assets(|asset| asset == id),
            A::ClearUnused => {
                let used: Vec<Id> = {
                    let edit = &self.state.edit;
                    let assets = edit.project.assets.iter().map(|a| a.id);
                    assets.filter(|id| edit.is_used(*id)).collect()
                };
                self.forget_assets(|asset| !used.contains(&asset))
            }
            A::Select(selected) => {
                self.state.edit.selected = selected;
                self.state.edit.text_revision += 1;
                self.editor.tag = None;
                if self.state.edit.picking.take().is_some() {
                    self.apply_preview();
                }
                self.reveal();
                self.edit_changed()
            }
            A::TogglePlay => self.edit_toggle_play(),
            A::Seek(t) => self.edit_seek(t),
            A::Step(frames) => {
                self.edit_pause();
                let fps = self.state.edit.project.frame_rate().as_f64();
                self.edit_seek(self.state.edit.position + f64::from(frames) / fps)
            }
            A::Split => {
                let at = self.state.edit.position;
                let mut new = None;
                let update = self.edit(None, |p| {
                    new = p.split(at);
                    new.is_some()
                });
                match new {
                    Some(id) => {
                        self.state.edit.selected = Selected::Clip(id);
                        update
                    }
                    None => self.edit_error("Move the playhead inside a clip to split it"),
                }
            }
            A::Delete => {
                let selected = self.state.edit.selected;
                let hooked = !self.state.edit.project.timeline.hook.is_empty();
                if let Selected::Effects(_) = selected {
                    // The clip stays, as it was before them.
                    let update = self.retime_clip(EditClip::reset);
                    self.state.edit.selected = Selected::Nothing;
                    return update;
                }
                let update = self.edit(None, |p| match selected {
                    Selected::Nothing | Selected::Effects(_) => false,
                    Selected::Clip(id) => {
                        let before = p.timeline.clips.len();
                        p.timeline.clips.retain(|c| c.id != id);
                        p.timeline.clips.len() != before
                    }
                    Selected::Text(id) => {
                        let before = p.timeline.texts.len();
                        p.timeline.texts.retain(|t| t.id != id);
                        p.timeline.texts.len() != before
                    }
                    Selected::Music => p.timeline.music.take().is_some(),
                    Selected::Moment(id) => {
                        let before = p.timeline.hook.len();
                        p.timeline.hook.retain(|m| m.id != id);
                        p.timeline.hook.len() != before
                    }
                    Selected::Layer(id) => {
                        let before = p.timeline.layers.len();
                        p.timeline.layers.retain(|l| l.id != id);
                        p.timeline.layers.len() != before
                    }
                    Selected::Blur(id) => {
                        let before = p.timeline.blurs.len();
                        p.timeline.blurs.retain(|b| b.id != id);
                        p.timeline.blurs.len() != before
                    }
                });
                if update != Update::Nothing {
                    self.state.edit.selected = Selected::Nothing;
                    // The last one deleted, the hook's row goes with it.
                    if hooked && self.state.edit.project.timeline.hook.is_empty() {
                        self.state.edit.hook_open = false;
                    }
                }
                update
            }
            A::Duplicate => {
                let (Selected::Clip(id)
                | Selected::Text(id)
                | Selected::Layer(id)
                | Selected::Blur(id)) = self.state.edit.selected
                else {
                    return Update::Nothing;
                };
                let mut new = None;
                let update = self.edit(None, |p| {
                    new = p.duplicate(id);
                    new.is_some()
                });
                if let Some(new) = new {
                    self.state.edit.selected = match self.state.edit.selected {
                        Selected::Text(_) => Selected::Text(new),
                        Selected::Layer(_) => Selected::Layer(new),
                        Selected::Blur(_) => Selected::Blur(new),
                        _ => Selected::Clip(new),
                    };
                    self.reveal();
                }
                update
            }
            A::Nudge(right) => match self.state.edit.selected {
                Selected::Clip(id) => self.edit(None, |p| p.timeline.nudge(id, right)),
                Selected::Moment(id) => self.edit(None, |p| p.timeline.nudge_moment(id, right)),
                _ => Update::Nothing,
            },
            A::MoveClip(id, t) => self.edit(None, |p| p.timeline.move_clip(id, t)),
            A::Trim(id, start, end) => {
                if !start.is_finite() || !end.is_finite() {
                    return Update::Nothing;
                }
                self.edit(None, |p| p.trim(id, start, end))
            }
            A::TrimToPlayhead(start) => self.trim_to_playhead(start),
            A::Set(param, value) => self.set_param(param, value),
            A::SetFilter(filter) => self.edit_clip(|c| c.filter = filter),
            A::Rotate => self.edit_clip(|c| c.rotation = (c.rotation + 1) % 4),
            A::SetRotation(turns) => self.edit_clip(|c| c.rotation = turns % 4),
            A::Flip => self.edit_clip(|c| c.flip = !c.flip),
            A::ResetClip => self.retime_clip(EditClip::reset),
            A::AddText => {
                if self.state.edit.project.timeline.clips.is_empty() {
                    return self.edit_error("Put a video on the timeline first");
                }
                self.edit_pause();
                let edit = &self.state.edit;
                // At the very end nothing would show it.
                let last = edit.project.timeline.length() - 1.0;
                let at = edit.position.min(last.max(0.0));
                // In the colour Settings → Edit gives new texts.
                let color = self.state.settings.edit.text_color;
                let mut new = None;
                let update = self.edit(None, |p| {
                    new = Some(p.add_text(at, color));
                    true
                });
                if let Some(new) = new {
                    // On the picture, where it is typed in at once.
                    self.state.edit.position = at;
                    self.state.edit.selected = Selected::Text(new);
                    self.state.edit.typing = Some(new);
                    self.state.edit.text_revision += 1;
                    // What is typed belongs to adding it, for undo.
                    self.editor.tag = Some(Tag::Text(new));
                }
                update
            }
            A::StartTyping(id) => {
                if self.state.edit.project.text(id).is_none() {
                    return Update::Nothing;
                }
                self.edit_pause();
                self.state.edit.selected = Selected::Text(id);
                self.state.edit.typing = Some(id);
                self.reveal();
                self.edit_changed()
            }
            A::StopTyping => self.stop_typing(),
            A::TypeText(id, text) => {
                let text = clean_text(&text);
                self.edit(Some(Tag::Text(id)), |p| {
                    change(&mut p.timeline.texts, id, |t| t.text = text)
                })
            }
            A::SetTextColor(color) => {
                let color = TEXT_COLORS[color.min(TEXT_COLORS.len() - 1)];
                self.edit_text(|t| t.color = color)
            }
            A::SetTextStyle(style) => self.edit_text(|t| t.style = style),
            A::MoveText(id, x, y) => {
                if !x.is_finite() || !y.is_finite() {
                    return Update::Nothing;
                }
                self.edit(None, |p| {
                    change(&mut p.timeline.texts, id, |t| {
                        t.x = x.clamp(0.0, 1.0);
                        t.y = y.clamp(0.0, 1.0);
                    })
                })
            }
            A::SizeText(id, x, y, size) => {
                if ![x, y, size].iter().all(|v| v.is_finite()) {
                    return Update::Nothing;
                }
                self.state.edit.selected = Selected::Text(id);
                self.edit(None, |p| {
                    change(&mut p.timeline.texts, id, |t| {
                        t.x = x.clamp(0.0, 1.0);
                        t.y = y.clamp(0.0, 1.0);
                        t.size = size.clamp(TEXT_SIZE.0, TEXT_SIZE.1);
                    })
                })
            }
            A::TimeText(id, start, end) => {
                if !start.is_finite() || !end.is_finite() {
                    return Update::Nothing;
                }
                self.edit(None, |p| {
                    let start = p.timeline.within(start);
                    change(&mut p.timeline.texts, id, |t| {
                        t.start = start;
                        t.end = end.max(t.start + MIN_LENGTH);
                    })
                })
            }
            A::AddBlur => {
                if self.state.edit.project.timeline.clips.is_empty() {
                    return self.edit_error("Put a video on the timeline first");
                }
                let edit = &self.state.edit;
                let last = edit.project.timeline.length() - 1.0;
                let at = edit.position.min(last.max(0.0));
                let mut new = None;
                let update = self.edit(None, |p| {
                    new = Some(p.add_blur(at));
                    true
                });
                if let Some(new) = new {
                    self.state.edit.selected = Selected::Blur(new);
                }
                update
            }
            A::PlaceBlur(id, x, y, width, height) => {
                if ![x, y, width, height].iter().all(|v| v.is_finite()) {
                    return Update::Nothing;
                }
                self.state.edit.selected = Selected::Blur(id);
                self.edit(None, |p| {
                    change(&mut p.timeline.blurs, id, |b| {
                        (b.x, b.y, b.width, b.height) = (x, y, width, height);
                        b.settle();
                    })
                })
            }
            A::TimeBlur(id, start, end) => {
                if !start.is_finite() || !end.is_finite() {
                    return Update::Nothing;
                }
                self.edit(None, |p| {
                    let start = p.timeline.within(start);
                    change(&mut p.timeline.blurs, id, |b| {
                        b.start = start;
                        b.end = end.max(b.start + MIN_LENGTH);
                    })
                })
            }
            A::Copy => {
                if !self.copy_selected() {
                    return Update::Nothing;
                }
                self.edit_changed()
            }
            A::Cut => {
                if !self.copy_selected() {
                    return Update::Nothing;
                }
                self.do_edit_action(A::Delete)
            }
            A::Paste(place) => self.paste(place),
            A::AddToHook(from, to) => self.add_to_hook(from, to),
            A::PlaceMoment(id, at, reach) => self.place_moment(id, at, reach),
            A::Grab(item, grip, at) => self.grab(item, grip, at),
            A::DragTo { at, pixel, snap } => self.drag_to(at, pixel, snap),
            A::Drop => self.let_go(),
            A::CancelDrag => self.cancel_drag(),
            A::PlayHook => self.play_hook(),
            A::Hook => {
                let edit = &mut self.state.edit;
                if edit.project.timeline.clips.is_empty() {
                    return self.edit_error("Put a video on the timeline first");
                }
                if !edit.project.timeline.hook.is_empty() {
                    return self.play_hook();
                }
                edit.hook_open = !edit.hook_open;
                self.edit_changed()
            }
            A::DeleteHook => {
                self.state.edit.hook_open = false;
                if let Selected::Moment(_) = self.state.edit.selected {
                    self.state.edit.selected = Selected::Nothing;
                }
                let update = self.edit(None, |p| {
                    let hook = &mut p.timeline.hook;
                    !std::mem::take(hook).is_empty()
                });
                match update {
                    Update::Nothing => self.edit_changed(),
                    update => update,
                }
            }
            A::ToggleFullScreen => {
                self.state.edit.full_screen = !self.state.edit.full_screen;
                // Drawn again at the new size.
                self.editor.applied.filter.clear();
                self.apply_preview();
                self.edit_changed()
            }
            A::MoveLayer(id, x, y, size) => {
                if ![x, y, size].iter().all(|v| v.is_finite()) {
                    return Update::Nothing;
                }
                self.state.edit.selected = Selected::Layer(id);
                self.edit(None, |p| p.place_layer(id, x, y, size))
            }
            A::TimeLayer(id, start, end) => {
                if !start.is_finite() || !end.is_finite() {
                    return Update::Nothing;
                }
                self.edit(None, |p| p.time_layer(id, start, end))
            }
            A::ArrangeLayer(whole) => {
                let Selected::Layer(id) = self.state.edit.selected else {
                    return Update::Nothing;
                };
                // Over the whole picture: as wide as it, unless that makes it
                // taller.
                let project = &self.state.edit.project;
                let size = match (whole, project.layer(id)) {
                    (true, Some(layer)) => {
                        let (cw, ch) = project.canvas();
                        let (aw, ah) = project.layer_size(layer).unwrap_or((cw, ch));
                        let fits =
                            f64::from(ch) * f64::from(aw) / (f64::from(cw) * f64::from(ah.max(1)));
                        fits.min(1.0)
                    }
                    (false, Some(layer)) => layer.size,
                    (_, None) => return Update::Nothing,
                };
                self.edit(None, |p| p.place_layer(id, 0.5, 0.5, size))
            }
            A::PickPart(again) => self.pick_part(again),
            A::StopPicking => {
                if self.state.edit.picking.take().is_none() {
                    return Update::Nothing;
                }
                self.apply_preview();
                self.edit_changed()
            }
            A::CutPart(crop) => self.cut_part(crop),
            A::SetCutOut(on) => self.set_part_cut_out(on),
            A::SetSeeThrough(on) => self.edit_layer(|l| {
                if let Some(part) = &mut l.part {
                    part.see_through = on;
                }
            }),
            A::SavePart => self.save_part(),
            A::SetMusicFade(on) => self.edit(None, |p| match &mut p.timeline.music {
                Some(music) => {
                    music.fade_out = on;
                    true
                }
                None => false,
            }),
            A::SetAspect(aspect) => self.edit(None, |p| {
                p.timeline.aspect = aspect;
                true
            }),
            A::SetFit(fit) => self.edit(None, |p| {
                p.timeline.fit = fit;
                true
            }),
            A::SetQuality(quality) => self.edit(None, |p| {
                p.timeline.quality = quality;
                true
            }),
            A::OutputNameEdited(name) => {
                self.state.edit.output_name = name;
                self.edit_changed()
            }
            A::SetVolume(volume) => {
                self.state.edit.volume = volume.clamp(0.0, 1.0);
                self.state.edit.muted = false;
                self.apply_preview();
                self.edit_changed()
            }
            A::ToggleMute => {
                self.state.edit.muted = !self.state.edit.muted;
                self.apply_preview();
                self.edit_changed()
            }
            A::Zoom(zoom) => {
                self.state.edit.zoom = zoom.clamp(ZOOM.0, ZOOM.1);
                self.edit_changed()
            }
            A::Undo => self.undo(false),
            A::Redo => self.undo(true),
            A::ClearTimeline => {
                let update = self.edit(None, |p| {
                    p.timeline.clips.clear();
                    p.timeline.texts.clear();
                    p.timeline.layers.clear();
                    p.timeline.blurs.clear();
                    p.timeline.music = None;
                    true
                });
                self.state.edit.selected = Selected::Nothing;
                self.state.edit.hook_open = false;
                update
            }
            A::Export => self.export_edit(),
            A::CancelExport => {
                if self.state.edit.export.take().is_none() {
                    return Update::Nothing;
                }
                self.editor.service.cancel_export();
                self.state.edit.status = "Export cancelled".into();
                tracing::warn!("Edit: export cancelled");
                self.edit_changed()
            }
        }
    }

    pub(super) fn edit_changed(&mut self) -> Update {
        self.state.edit.revision += 1;
        Update::Edit
    }

    pub(super) fn edit_error(&mut self, message: impl Into<String>) -> Update {
        let message = message.into();
        tracing::warn!("Edit: {message}");
        self.state.edit.status = message;
        self.state.edit.failed = true;
        self.edit_changed()
    }

    /// Changes the timeline, with undo. The hook stays on its pictures.
    fn edit(&mut self, tag: Option<Tag>, change: impl FnOnce(&mut EditProject) -> bool) -> Update {
        // Something added by itself while another is dragged comes after it.
        self.let_go();
        let edit = &mut self.state.edit;
        let before = edit.project.timeline.clone();
        if !change(&mut edit.project) {
            return Update::Nothing;
        }
        edit.project.settle_hook();
        if edit.project.timeline == before {
            return Update::Nothing;
        }
        if tag.is_none() || tag != self.editor.tag {
            edit.undo.push(before);
            if edit.undo.len() > MAX_UNDO {
                edit.undo.remove(0);
            }
        }
        self.editor.tag = tag;
        edit.redo.clear();
        self.timeline_changed()
    }

    pub(super) fn timeline_changed(&mut self) -> Update {
        let edit = &mut self.state.edit;
        let timeline = &edit.project.timeline;
        edit.position = edit.position.min(timeline.length());
        // The hook playing, with the music held back, stops with an edit.
        let hook_was_playing = edit.hook_playing.take().is_some();
        edit.flash_at = None;
        if edit.export.is_none() {
            edit.status.clear();
            edit.failed = false;
        }
        if hook_was_playing {
            self.edit_pause();
        }
        self.settle_picking();
        self.settle_cutout();
        self.keep_files();
        self.check_files();
        self.request_thumbs();
        self.load_preview();
        // The first blur needs a frame to blur: a still preview draws its
        // frame again.
        let blurs = !self.state.edit.project.timeline.blurs.is_empty();
        if blurs && !self.editor.blurs && !self.state.edit.playing {
            let tag = self.editor.tag.take();
            self.jump(self.state.edit.position);
            self.editor.tag = tag;
        }
        self.editor.blurs = blurs;
        self.edit_changed()
    }

    fn edit_clip(&mut self, set: impl FnOnce(&mut EditClip)) -> Update {
        let selected = self.state.edit.selected;
        let (Selected::Clip(id) | Selected::Effects(id)) = selected else {
            return Update::Nothing;
        };
        let update = self.edit(None, |p| change(&mut p.timeline.clips, id, set));
        // Without effects left to select, their clip is.
        let edit = &mut self.state.edit;
        if edit.project.clip(id).is_some_and(|c| !c.has_effects()) {
            edit.selected = Selected::Clip(id);
        }
        update
    }

    /// Changes the selected clip, how fast it plays too. The playhead stays
    /// on the same picture.
    fn retime_clip(&mut self, set: impl FnOnce(&mut EditClip)) -> Update {
        let edit = &self.state.edit;
        let at = edit.project.timeline.to_sequence(edit.position);
        let update = self.edit_clip(set);
        let position = self.state.edit.project.timeline.from_sequence(at);
        self.state.edit.position = position;
        update
    }

    fn edit_text(&mut self, set: impl FnOnce(&mut TextItem)) -> Update {
        match self.state.edit.selected {
            Selected::Text(id) => self.edit(None, |p| change(&mut p.timeline.texts, id, set)),
            _ => Update::Nothing,
        }
    }

    fn edit_layer(&mut self, set: impl FnOnce(&mut Layer)) -> Update {
        match self.state.edit.selected {
            Selected::Layer(id) => self.edit(None, |p| change(&mut p.timeline.layers, id, set)),
            _ => Update::Nothing,
        }
    }

    fn set_param(&mut self, param: EditParam, value: f64) -> Update {
        if !value.is_finite() {
            return Update::Nothing;
        }
        let unit = value.clamp(-1.0, 1.0);
        match param {
            EditParam::Speed => self.retime_clip(|c| c.set_speed(value)),
            EditParam::Volume => self.edit_clip(|c| c.volume = value.clamp(0.0, MAX_VOLUME)),
            EditParam::Brightness => self.edit_clip(|c| c.brightness = unit),
            EditParam::Contrast => self.edit_clip(|c| c.contrast = unit),
            EditParam::Saturation => self.edit_clip(|c| c.saturation = unit),
            EditParam::FadeIn => self.edit_clip(|c| c.fade_in = value.clamp(0.0, MAX_FADE)),
            EditParam::FadeOut => self.edit_clip(|c| c.fade_out = value.clamp(0.0, MAX_FADE)),
            EditParam::MusicVolume => self.edit(None, |p| match &mut p.timeline.music {
                Some(music) => {
                    music.volume = value.clamp(0.0, MAX_VOLUME);
                    true
                }
                None => false,
            }),
            EditParam::LayerVolume => self.edit_layer(|l| l.volume = value.clamp(0.0, MAX_VOLUME)),
            EditParam::LayerOpacity => self.edit_layer(|l| l.opacity = value.clamp(0.0, 1.0)),
            EditParam::BlurStrength => match self.state.edit.selected {
                Selected::Blur(id) => self.edit(None, |p| {
                    change(&mut p.timeline.blurs, id, |b| {
                        b.strength = value.clamp(0.0, 1.0)
                    })
                }),
                _ => Update::Nothing,
            },
        }
    }

    fn trim_to_playhead(&mut self, start: bool) -> Update {
        let edit = &self.state.edit;
        let at = edit.position;
        // What has a time of its own keeps to the frame shown.
        let at = match edit.selected {
            Selected::Text(_) | Selected::Blur(_) | Selected::Layer(_) => {
                edit.project.frames().shown(at)
            }
            _ => at,
        };
        if let Selected::Text(id) = edit.selected {
            return self.edit(None, |p| {
                change(&mut p.timeline.texts, id, |t| {
                    if start && at < t.end - MIN_LENGTH {
                        t.start = at;
                    } else if !start && at > t.start + MIN_LENGTH {
                        t.end = at;
                    }
                })
            });
        }
        if let Selected::Blur(id) = edit.selected {
            return self.edit(None, |p| {
                change(&mut p.timeline.blurs, id, |b| {
                    if start && at < b.end - MIN_LENGTH {
                        b.start = at;
                    } else if !start && at > b.start + MIN_LENGTH {
                        b.end = at;
                    }
                })
            });
        }
        if let Selected::Layer(id) = edit.selected {
            let Some((from, to)) = edit.project.layer(id).map(|l| (l.start, l.end)) else {
                return Update::Nothing;
            };
            return match start {
                true if at < to - MIN_LENGTH => self.edit(None, |p| p.time_layer(id, at, to)),
                false if at > from + MIN_LENGTH => self.edit(None, |p| p.time_layer(id, from, at)),
                _ => Update::Nothing,
            };
        }
        let Some((index, into)) = edit.project.timeline.locate(at) else {
            return Update::Nothing;
        };
        let clip = &edit.project.timeline.clips[index];
        let (id, left) = (clip.id, clip.length() - into);
        if into < MIN_LENGTH && !start || left < MIN_LENGTH && start {
            return Update::Nothing;
        }
        let begin = at - into;
        if start {
            // The playhead stays on the picture that is now first.
            self.state.edit.position = begin;
            self.edit(None, |p| p.trim(id, into, 0.0))
        } else {
            self.edit(None, |p| p.trim(id, 0.0, -left))
        }
    }

    // ---- text boxes, copy and paste ----

    /// Ends the typing in a text's box. A box left empty goes, with the
    /// typing's undo step: one only added and left empty, as if it never was.
    fn stop_typing(&mut self) -> Update {
        let Some(id) = self.state.edit.typing.take() else {
            return Update::Nothing;
        };
        let typed = self.editor.tag == Some(Tag::Text(id));
        self.editor.tag = None;
        let edit = &mut self.state.edit;
        let empty = edit
            .project
            .text(id)
            .is_some_and(|t| t.text.trim().is_empty());
        if !empty {
            return self.edit_changed();
        }
        if edit.selected == Selected::Text(id) {
            edit.selected = Selected::Nothing;
        }
        if !typed {
            return self.edit(None, |p| {
                p.timeline.texts.retain(|t| t.id != id);
                true
            });
        }
        edit.project.timeline.texts.retain(|t| t.id != id);
        edit.redo.clear();
        if edit.undo.last() == Some(&edit.project.timeline) {
            edit.undo.pop();
        }
        self.timeline_changed()
    }

    /// Moves the playhead to where the selected text, blur, what is on top or
    /// a clip's effects show, unless they show there already: they are seen,
    /// and can be changed on the picture. When they show stays as it is.
    fn reveal(&mut self) {
        let edit = &self.state.edit;
        if let Selected::Effects(id) = edit.selected {
            let timeline = &edit.project.timeline;
            let mut clips = timeline.clips.iter().zip(timeline.starts());
            if let Some((clip, start)) = clips.find(|(c, _)| c.id == id) {
                if !(start..start + clip.length()).contains(&edit.position) {
                    self.edit_seek(start);
                }
            }
            return;
        }
        let (Selected::Text(id) | Selected::Layer(id) | Selected::Blur(id)) = edit.selected else {
            return;
        };
        if let Some(at) = edit.project.moment_of(id, edit.position) {
            self.edit_seek(at);
        }
    }

    /// Copies the selected clip, text, blur or what is on top; whether there
    /// was one.
    fn copy_selected(&mut self) -> bool {
        let edit = &mut self.state.edit;
        let (Selected::Clip(id) | Selected::Text(id) | Selected::Layer(id) | Selected::Blur(id)) =
            edit.selected
        else {
            return false;
        };
        edit.copied = edit.project.copy(id);
        edit.copied.is_some()
    }

    /// Pastes what was copied at the playhead, and selects it.
    fn paste(&mut self, place: Option<(f64, f64)>) -> Update {
        let Some(copied) = self.state.edit.copied.clone() else {
            return Update::Nothing;
        };
        let clip = matches!(copied, Copied::Clip(_));
        if self.state.edit.project.timeline.clips.is_empty() && !clip {
            return self.edit_error("Put a video on the timeline first");
        }
        let edit = &self.state.edit;
        // A clip goes after the selected one, or the one at the playhead.
        let timeline = &edit.project.timeline;
        let after = match edit.selected {
            Selected::Clip(id) if clip => timeline
                .clips
                .iter()
                .position(|c| c.id == id)
                .map(|i| timeline.starts()[i]),
            _ => None,
        };
        let at = after.unwrap_or(edit.position);
        let mut new = None;
        let update = self.edit(None, |p| {
            new = p.paste(&copied, at, place);
            new.is_some()
        });
        let Some(new) = new else {
            return self.edit_error("What was copied is no longer in media");
        };
        self.state.edit.selected = match copied {
            Copied::Text(_) => Selected::Text(new),
            Copied::Blur(_) => Selected::Blur(new),
            Copied::Layer(_) => Selected::Layer(new),
            Copied::Clip(_) => Selected::Clip(new),
        };
        update
    }

    // ---- hook ----

    /// Puts the part of the video between `from` and `to`, in either order,
    /// in the hook.
    fn add_to_hook(&mut self, from: f64, to: f64) -> Update {
        if !from.is_finite() || !to.is_finite() {
            return Update::Nothing;
        }
        if self.state.edit.project.timeline.clips.is_empty() {
            return self.edit_error("Put a video on the timeline first");
        }
        let (from, to) = (from.min(to), from.max(to));
        if to - from < MIN_LENGTH {
            return self.edit_error("Drag across a longer part of the video");
        }
        let mut added = Vec::new();
        let update = self.edit(None, |p| {
            added = p.add_to_hook(from, to);
            !added.is_empty()
        });
        let Some(&first) = added.first() else {
            return self.edit_error("That part is already in the hook");
        };
        let edit = &mut self.state.edit;
        edit.selected = Selected::Moment(first);
        edit.status =
            "Picked for the hook: drag it to the start of the Hook row to play it first".into();
        update
    }

    /// A moment dropped along the hook's row: into the intro at the start,
    /// or back under its part.
    fn place_moment(&mut self, id: Id, at: f64, reach: f64) -> Update {
        let update = self.edit(None, |p| p.timeline.place_moment(id, at, reach));
        self.state.edit.selected = Selected::Moment(id);
        self.say_where(id, true);
        if update == Update::Nothing {
            self.edit_changed()
        } else {
            update
        }
    }

    /// Says what the hook is now, after its moment `id` was moved.
    fn say_where(&mut self, id: Id, was_placed: bool) {
        let edit = &mut self.state.edit;
        let timeline = &edit.project.timeline;
        let count = timeline.intro().count();
        edit.status = if timeline.intro().any(|m| m.id == id) {
            format!(
                "Hook: {count} {}, {:.1} s, played before the video",
                if count == 1 { "moment" } else { "moments" },
                timeline.hook_length()
            )
        } else if was_placed {
            "Back under its part: drag it to the start of the Hook row to play it first".into()
        } else {
            "Picked for the hook: drag it to the start of the Hook row to play it first".into()
        };
    }

    // ---- dragging on the timeline ----

    /// Where an edge of a clip dragged to `t` goes: a frame, or what is near
    /// where a pixel of the timeline is `pixel` long.
    /// `from` is where the edge was.
    pub fn snapped(&self, t: f64, from: f64, pixel: f64, snap: bool) -> f64 {
        let edit = &self.state.edit;
        let reach = if snap { SNAP_PIXELS * pixel } else { 0.0 };
        let playhead = (!edit.playing).then_some(edit.position);
        edit.project.snap(t, from, reach, playhead).0
    }

    /// Takes hold of something on the timeline, and selects it. The playhead
    /// stays where it is.
    fn grab(&mut self, item: Timed, grip: Grip, at: f64) -> Update {
        let edit = &mut self.state.edit;
        if !at.is_finite() || edit.project.span(item).is_none() {
            return Update::Nothing;
        }
        if edit.selected != item.into() {
            edit.selected = item.into();
            edit.text_revision += 1;
        }
        edit.drag = Some(Drag {
            item,
            grip,
            from: at,
            before: edit.project.timeline.clone(),
            playhead: None,
            pulled: None,
        });
        if edit.picking.take().is_some() {
            self.apply_preview();
        }
        self.edit_changed()
    }

    /// Drags it from where it was taken hold of, and has the preview show it.
    fn drag_to(&mut self, at: f64, pixel: f64, snap: bool) -> Update {
        let edit = &mut self.state.edit;
        let Some(drag) = &edit.drag else {
            return Update::Nothing;
        };
        if !at.is_finite() || !pixel.is_finite() {
            return Update::Nothing;
        }
        let pull = Pull {
            grip: drag.grip,
            by: at - drag.from,
            reach: if snap { SNAP_PIXELS * pixel } else { 0.0 },
            room: HOOK_PIXELS * pixel,
            playhead: (!edit.playing).then(|| edit.playhead()),
        };
        let mut project = EditProject {
            timeline: drag.before.clone(),
            ..std::mem::take(&mut edit.project)
        };
        let pulled = project.pull(drag.item, &pull);
        edit.project = project;
        let Some(pulled) = pulled else {
            return self.cancel_drag();
        };
        let Some(drag) = &mut edit.drag else {
            return Update::Nothing;
        };
        let was = drag.pulled.replace(pulled);
        if was == Some(pulled) {
            return Update::Nothing;
        }
        if edit.playing {
            self.apply_preview();
            return Update::EditPosition;
        }
        drag.playhead.get_or_insert(edit.position);
        // While its place among the hook's moments changes, its picture
        // doesn't.
        match was.is_some_and(|was| was.look == pulled.look) {
            true => Update::EditPosition,
            false => self.edit_seek(pulled.look),
        }
    }

    /// Lets go of what is dragged: where it is now is one undo step.
    pub(super) fn let_go(&mut self) -> Update {
        let Some(drag) = self.state.edit.drag.take() else {
            return Update::Nothing;
        };
        let after = std::mem::replace(&mut self.state.edit.project.timeline, drag.before);
        let was_placed = |id: Id| {
            let hook = &self.state.edit.project.timeline.hook;
            hook.iter().any(|m| m.id == id && m.placed)
        };
        let moment = match drag.item {
            Timed::Moment(id) => Some((id, was_placed(id))),
            _ => None,
        };
        let update = self.edit(None, |p| {
            p.timeline = after;
            true
        });
        if let Some((id, was_placed)) = moment.filter(|_| update != Update::Nothing) {
            self.say_where(id, was_placed);
        }
        self.back_to(drag.playhead);
        self.edit_changed()
    }

    /// Puts what is dragged back where it was.
    fn cancel_drag(&mut self) -> Update {
        let Some(drag) = self.state.edit.drag.take() else {
            return Update::Nothing;
        };
        self.state.edit.project.timeline = drag.before;
        match drag.playhead {
            Some(_) => self.back_to(drag.playhead),
            None => self.apply_preview(),
        }
        self.edit_changed()
    }

    /// The preview shows the playhead's moment again after a drag.
    fn back_to(&mut self, playhead: Option<f64>) {
        if let Some(at) = playhead.filter(|_| !self.state.edit.playing) {
            self.jump(at);
        }
    }

    /// Plays the hook's moments one after another, then the video from its
    /// start: what the export plays.
    fn play_hook(&mut self) -> Update {
        let timeline = &self.state.edit.project.timeline;
        let Some(from) = timeline
            .intro()
            .next()
            .and_then(|m| timeline.moment_span(m))
        else {
            return self.edit_error(if timeline.hook.is_empty() {
                "Drag under the video to pick a moment for the hook first"
            } else {
                "Drag a moment to the start of the Hook row to play it first"
            });
        };
        if self.editor.sequence.is_empty() {
            return Update::Nothing;
        }
        let edit = &mut self.state.edit;
        edit.hook_playing = Some(0);
        edit.flash_at = None;
        edit.playing = true;
        self.jump(from.0);
        self.pause_for_edit();
        self.preview("play", |p| p.play());
        // The music comes in with the video, as in the export.
        self.preview_music("pause", |p| p.pause());
        self.edit_changed()
    }

    /// While the hook plays: on to its next moment, or to the video, when
    /// the one playing is over.
    fn follow_hook(&mut self, ended: bool) -> Option<Update> {
        let edit = &self.state.edit;
        let index = edit.hook_playing?;
        let timeline = &edit.project.timeline;
        let spans: Vec<(f64, f64)> = timeline
            .intro()
            .filter_map(|m| timeline.moment_span(m))
            .collect();
        let Some(&(_, to)) = spans.get(index) else {
            self.state.edit.hook_playing = None;
            return None;
        };
        if !ended && edit.position < to - 0.02 {
            return Some(Update::EditPosition);
        }
        match spans.get(index + 1) {
            // One that goes on where this one ends plays on.
            Some(&(from, _)) if (from - to).abs() < 1e-6 => {
                self.state.edit.hook_playing = Some(index + 1);
                Some(Update::EditPosition)
            }
            Some(&(from, _)) => {
                self.jump(from);
                let edit = &mut self.state.edit;
                edit.hook_playing = Some(index + 1);
                edit.flash_at = Some(from);
                Some(self.edit_changed())
            }
            None => {
                self.jump(0.0);
                let edit = &mut self.state.edit;
                edit.hook_playing = None;
                edit.flash_at = Some(0.0);
                self.apply_preview();
                self.sync_music();
                Some(self.edit_changed())
            }
        }
    }

    fn undo(&mut self, redo: bool) -> Update {
        let edit = &mut self.state.edit;
        let (from, to) = match redo {
            false => (&mut edit.undo, &mut edit.redo),
            true => (&mut edit.redo, &mut edit.undo),
        };
        let Some(timeline) = from.pop() else {
            return Update::Nothing;
        };
        to.push(std::mem::replace(&mut edit.project.timeline, timeline));
        // Media removed in the meantime can't come back.
        edit.project.drop_orphans();
        edit.text_revision += 1;
        self.drop_lost_selection();
        self.editor.tag = None;
        self.timeline_changed()
    }

    /// Whether what was selected isn't there any more.
    fn drop_lost_selection(&mut self) -> bool {
        let edit = &mut self.state.edit;
        let gone = match edit.selected {
            Selected::Nothing => false,
            Selected::Clip(id) => edit.project.clip(id).is_none(),
            Selected::Text(id) => edit.project.text(id).is_none(),
            Selected::Music => edit.project.timeline.music.is_none(),
            Selected::Moment(id) => !edit.project.timeline.hook.iter().any(|m| m.id == id),
            Selected::Layer(id) => edit.project.layer(id).is_none(),
            Selected::Blur(id) => edit.project.blur(id).is_none(),
            Selected::Effects(id) => !edit.project.clip(id).is_some_and(EditClip::has_effects),
        };
        if edit
            .typing
            .is_some_and(|id| edit.project.text(id).is_none())
        {
            edit.typing = None;
        }
        if gone {
            edit.selected = Selected::Nothing;
        }
        gone
    }

    // ---- parts of the video ----

    /// Shows the whole picture of the clip at the playhead, to draw a box on.
    fn pick_part(&mut self, again: bool) -> Update {
        let edit = &self.state.edit;
        let timeline = &edit.project.timeline;
        if timeline.clips.is_empty() {
            return self.edit_error("Put a video on the timeline first");
        }
        if self.editor.players.is_none() || edit.preview_error.is_some() {
            return self.edit_error("Cutting out a part needs the preview");
        }
        let picking = match (again, edit.selected) {
            (false, _) => Picking::New,
            (true, Selected::Layer(id))
                if edit.project.layer(id).is_some_and(|l| l.part.is_some()) =>
            {
                // Where it shows, its own clip is at the playhead.
                if edit.project.alone(id).is_none() {
                    return self.edit_error("This part is never shown: its video isn't under it");
                }
                self.reveal();
                Picking::Change(id)
            }
            _ => return Update::Nothing,
        };
        self.edit_pause();
        let edit = &mut self.state.edit;
        edit.hook_playing = None;
        edit.flash_at = None;
        edit.status.clear();
        edit.failed = false;
        edit.picking = Some(picking);
        self.apply_preview();
        self.edit_changed()
    }

    /// The box is for something that is still there.
    fn settle_picking(&mut self) {
        let edit = &mut self.state.edit;
        let there = match edit.picking {
            None => return,
            Some(Picking::New) => !edit.project.timeline.clips.is_empty(),
            Some(Picking::Change(id)) => edit.project.layer(id).is_some(),
        };
        if !there {
            edit.picking = None;
        }
    }

    fn cut_part(&mut self, crop: StudioCrop) -> Update {
        // As far as it can be, inside the picture.
        let crop = StudioCrop::new(crop.x, crop.y, crop.width, crop.height);
        match self.state.edit.picking {
            None => Update::Nothing,
            Some(Picking::Change(id)) => self.edit(None, |p| {
                change(&mut p.timeline.layers, id, |l| {
                    if let Some(part) = &mut l.part {
                        part.crop = crop;
                    }
                })
            }),
            Some(Picking::New) => {
                let edit = &mut self.state.edit;
                edit.picking = None;
                // The end of the video shows its last moment.
                let at = edit
                    .position
                    .min(edit.project.timeline.length() - LAST_MOMENT);
                let mut new = None;
                let update = self.edit(None, |p| {
                    new = p.cut_part(crop, at);
                    new.is_some()
                });
                let Some(new) = new else {
                    return self.edit_error("This video has no picture to cut a part from");
                };
                self.state.edit.selected = Selected::Layer(new);
                self.state.edit.status = "Cut out: drag it on the video to place it".into();
                update
            }
        }
    }

    fn selected_part(&self) -> Option<(Id, crate::domain::editor::Part)> {
        match self.state.edit.selected {
            Selected::Layer(id) => Some((id, self.state.edit.project.layer(id)?.part?)),
            _ => None,
        }
    }

    fn set_part_cut_out(&mut self, on: bool) -> Update {
        if self.selected_part().is_none() || (on && !self.start_cutout()) {
            return Update::Nothing;
        }
        self.edit_layer(|l| {
            if let Some(part) = &mut l.part {
                part.cut_out = on;
            }
        })
    }

    /// Why nothing can be exported without its background yet.
    fn cutout_missing(&mut self) -> Option<&'static str> {
        if self.state.cutout.ready {
            return None;
        }
        Some(match self.state.cutout.setup {
            Some(_) => "Background removal is still being set up. Save when it is done.",
            None => "Background removal isn't set up. Switch it off and on again on the part.",
        })
    }

    /// Saves the selected part of the video as a video of its own.
    fn save_part(&mut self) -> Update {
        if self.state.edit.export.is_some() {
            return Update::Nothing;
        }
        let Some((id, part)) = self.selected_part() else {
            return Update::Nothing;
        };
        if self.state.edit.project.alone(id).is_none() {
            return self.edit_error("This part is never shown: its video isn't under it");
        }
        if part.cut_out {
            if let Some(reason) = self.cutout_missing() {
                return self.edit_error(reason);
            }
        }
        let project = &self.state.edit.project;
        let file = project
            .layer(id)
            .and_then(|l| project.asset(l.asset))
            .map(|a| a.path.clone())
            .unwrap_or_default();
        let name = part_name(&file, part.cut_out && part.see_through);
        let output = output_beside(&self.state, &file).join(name);
        self.start_export(output, Some(id))
    }

    // ---- media ----

    /// Opened to be edited: a video goes after what is on the timeline and is
    /// shown, anything else where files that are added go.
    fn open_files(&mut self, paths: Vec<PathBuf>) -> Update {
        if let Some(project) = self.project_among(&paths) {
            return self.on_project_action(ProjectAction::Open(project));
        }
        let (other, videos): (Vec<_>, Vec<_>) = paths
            .into_iter()
            .partition(|p| has_audio_extension(p) || has_image_extension(p));
        self.state.edit.failed = false;
        self.state.edit.status.clear();
        self.state.edit.show_new = !videos.is_empty();
        for path in videos {
            self.import(path, Place::Append);
        }
        match other.is_empty() {
            true => self.edit_changed(),
            false => self.add_files(other),
        }
    }

    fn add_files(&mut self, paths: Vec<PathBuf>) -> Update {
        if let Some(project) = self.project_among(&paths) {
            return self.on_project_action(ProjectAction::Open(project));
        }
        let place = if self.state.edit.project.timeline.clips.is_empty()
            && !self
                .state
                .edit
                .importing
                .iter()
                .any(|i| i.1 == Place::Append)
        {
            Place::Append
        } else {
            Place::Media
        };
        self.state.edit.failed = false;
        self.state.edit.status.clear();
        let on_top = match self.state.edit.project.timeline.clips.is_empty() {
            true => Place::Media,
            false => Place::Layer,
        };
        for path in paths {
            // Sound goes on the timeline only as music, when asked for; a
            // picture on top of the video, if there is one.
            let place = if has_audio_extension(&path) {
                Place::Media
            } else if has_image_extension(&path) {
                on_top
            } else {
                place
            };
            self.import(path, place);
        }
        self.edit_changed()
    }

    pub(super) fn drop_into_edit(&mut self, paths: Vec<PathBuf>) -> Update {
        let (media, other): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| {
            has_video_extension(p) || has_audio_extension(p) || has_image_extension(p)
        });
        for path in &other {
            tracing::warn!(
                "Ignoring dropped file {}: not a video, picture or sound file",
                file_name_lossy(path)
            );
        }
        if media.is_empty() {
            return Update::Nothing;
        }
        self.add_files(media)
    }

    /// Every video saved anywhere in the app comes here, by itself.
    pub(super) fn saved_to_edit(&mut self, outputs: &[PathBuf]) {
        self.arriving(|this| this.add_saved(outputs));
    }

    fn add_saved(&mut self, outputs: &[PathBuf]) {
        let place = match outputs {
            [_] => Place::IfEmpty,
            _ => Place::Media,
        };
        if outputs.len() > MAX_SAVED {
            tracing::info!(
                "Edit: added the first {MAX_SAVED} of {} files; add the others from their folder",
                outputs.len()
            );
        }
        let mut added = 0;
        for path in outputs.iter().take(MAX_SAVED) {
            // Saving never replaces a file, so media known under this name was
            // read from one that is gone.
            if let Some(id) = self.known_asset(path) {
                if !self.state.edit.is_used(id) {
                    self.forget_assets(|asset| asset == id);
                }
            }
            added += usize::from(self.import(path.clone(), place));
        }
        let elsewhere = self.state.mode != AppMode::Edit;
        if elsewhere {
            self.state.edit.unseen += added;
        }
        self.edit_changed();
        let Some(first) = outputs.first() else {
            return;
        };
        let folder = first.parent().map(file_name_lossy).unwrap_or_default();
        self.notify(Notice {
            kind: NoticeKind::Saved,
            title: match outputs.len() {
                1 => "Saved".to_owned(),
                n => format!("{n} videos saved"),
            },
            detail: match outputs.len() {
                1 => file_name_lossy(first),
                _ => format!("in {folder}"),
            },
            path: Some(first.clone()),
            in_edit: elsewhere && added > 0,
        });
    }

    /// Starts reading `path`. Returns whether it is (or will be) in Edit.
    fn import(&mut self, path: PathBuf, place: Place) -> bool {
        if let Some(id) = self.known_asset(&path) {
            if path.is_file() {
                self.state.edit.missing.remove(&id);
            }
            match place {
                Place::Media => {}
                // After the files chosen before it that are still being read.
                Place::Append => {
                    let order = self.state.edit.project.new_id();
                    self.state.edit.held.push((order, id));
                    self.place_held();
                }
                place => {
                    self.place(id, place);
                }
            }
            return true;
        }
        let tools = (
            self.tool_path(ToolKind::Ffmpeg),
            self.tool_path(ToolKind::Ffprobe),
        );
        let (Ok(ffmpeg), Ok(ffprobe)) = tools else {
            self.edit_error("FFmpeg and ffprobe are required to add media");
            return false;
        };
        let id = self.state.edit.project.new_id();
        self.state.edit.importing.push((id, place));
        self.editor.service.import(ImportRequest {
            id,
            path,
            ffmpeg,
            ffprobe,
        });
        true
    }

    /// The media read from `path`, unless another file has taken its place
    /// since.
    fn known_asset(&self, path: &Path) -> Option<Id> {
        let same = |kept: &Path| {
            let facts = |p: &Path| {
                std::fs::metadata(p)
                    .ok()
                    .map(|m| (m.len(), m.modified().ok()))
            };
            facts(kept) == facts(path)
        };
        let assets = self.state.edit.project.assets.iter();
        assets
            .filter(|a| a.path == path)
            .find(|a| a.kept.as_deref().is_none_or(same))
            .map(|a| a.id)
    }

    /// Holds on to the files on the timeline; undo may bring back more. A
    /// link that is the only one left stays until the media is removed.
    fn keep_files(&mut self) {
        let edit = &mut self.state.edit;
        let needed: BTreeSet<Id> = std::iter::once(&edit.project.timeline)
            .chain(&edit.undo)
            .chain(&edit.redo)
            .flat_map(|t| {
                let clips = t.clips.iter().map(|c| c.asset);
                let layers = t.layers.iter().map(|l| l.asset);
                clips.chain(layers).chain(t.music.iter().map(|m| m.asset))
            })
            .collect();
        for asset in &mut edit.project.assets {
            let needed = needed.contains(&asset.id);
            match &asset.kept {
                None if needed => asset.kept = self.editor.keeper.keep(&asset.path),
                Some(kept) if !needed && asset.path.is_file() => {
                    self.editor.keeper.release(kept);
                    asset.kept = None;
                }
                // The link itself is gone: back to the original.
                Some(kept) if !kept.is_file() => asset.kept = None,
                _ => {}
            }
        }
    }

    /// Which media can't be read any more. Returns whether that changed.
    fn check_files(&mut self) -> bool {
        let edit = &mut self.state.edit;
        let assets = edit.project.assets.iter();
        let missing: BTreeSet<Id> = assets
            .filter(|a| !a.file().is_file())
            .map(|a| a.id)
            .collect();
        let changed = missing != edit.missing;
        edit.missing = missing;
        if changed {
            edit.revision += 1;
        }
        changed
    }

    /// A file on the timeline that can't be read.
    fn missing_file(&self) -> Option<String> {
        let edit = &self.state.edit;
        let timeline = &edit.project.timeline;
        let used = timeline.clips.iter().map(|c| c.asset);
        let layers = timeline.layers.iter().map(|l| l.asset);
        used.chain(layers)
            .chain(timeline.music.iter().map(|m| m.asset))
            .find(|id| edit.missing.contains(id))
            .and_then(|id| edit.project.asset(id))
            .map(|a| {
                format!(
                    "{} is missing: find it in the media, or delete its clip",
                    a.name
                )
            })
    }

    fn place(&mut self, id: Id, place: Place) -> Update {
        let Some(asset) = self.state.edit.project.asset(id) else {
            return Update::Nothing;
        };
        let (video, audio) = (asset.has_video(), asset.has_audio);
        let picture = asset.is_picture();
        let empty = self.state.edit.project.timeline.clips.is_empty();
        // A picture only ever goes on top of the video.
        let place = match place {
            Place::Append if picture => Place::Layer,
            Place::IfEmpty if picture => Place::Media,
            place => place,
        };
        match place {
            Place::Media | Place::Instead(_) => Update::Nothing,
            Place::Layer if empty => self.edit_error("Put a video on the timeline first"),
            Place::Layer => {
                let at = self.state.edit.position;
                let mut new = None;
                let update = self.edit(None, |p| {
                    new = p.add_layer(id, at);
                    new.is_some()
                });
                match new {
                    Some(new) => {
                        self.state.edit.selected = Selected::Layer(new);
                        update
                    }
                    None => self.edit_error("It has no picture to put on top of the video"),
                }
            }
            Place::IfEmpty if !empty || !video => Update::Nothing,
            Place::IfEmpty | Place::Append if video => {
                let mut new = None;
                let update = self.edit(None, |p| {
                    new = p.append(id);
                    new.is_some()
                });
                if let Some(new) = new {
                    self.state.edit.selected = Selected::Clip(new);
                    if std::mem::take(&mut self.state.edit.show_new) {
                        let timeline = &self.state.edit.project.timeline;
                        let start = timeline.starts().last().copied().unwrap_or(0.0);
                        self.edit_pause();
                        self.edit_seek(start);
                    }
                }
                update
            }
            _ if audio => {
                let update = self.edit(None, |p| {
                    let volume = p.timeline.music.as_ref().map_or(0.5, |m| m.volume);
                    p.timeline.music = Some(Music {
                        asset: id,
                        volume,
                        fade_out: true,
                    });
                    true
                });
                self.state.edit.selected = Selected::Music;
                update
            }
            _ => self.edit_error("It has no sound to use as music"),
        }
    }

    /// Puts what was read for the timeline on it, in the order the files
    /// were chosen: each waits for the files chosen before it that are
    /// still being read.
    fn place_held(&mut self) {
        // Placing clears the status; a file that could not be read stays named.
        let edit = &self.state.edit;
        let error = edit.failed.then(|| edit.status.clone());
        loop {
            let edit = &mut self.state.edit;
            let Some(&(order, media)) = edit.held.iter().min_by_key(|(order, _)| *order) else {
                break;
            };
            let waits = edit
                .importing
                .iter()
                .any(|(id, place)| *place == Place::Append && *id < order);
            if waits {
                break;
            }
            edit.held.retain(|(held, _)| *held != order);
            self.place(media, Place::Append);
        }
        if let Some(status) = error {
            self.state.edit.status = status;
            self.state.edit.failed = true;
        }
    }

    fn forget_assets(&mut self, gone: impl Fn(Id) -> bool) -> Update {
        self.let_go();
        let edit = &mut self.state.edit;
        for asset in edit.project.assets.iter().filter(|a| gone(a.id)) {
            if let Some(kept) = &asset.kept {
                self.editor.keeper.release(kept);
            }
        }
        let before = edit.project.timeline.clone();
        edit.project.remove_assets(&gone);
        edit.thumbs.retain(|id, _| !gone(*id));
        edit.pictures.retain(|id, _| !gone(*id));
        edit.missing.retain(|id| !gone(*id));
        self.editor.pictures_asked.retain(|id| !gone(*id));
        if edit.project.timeline == before {
            return self.edit_changed();
        }
        // Its clips and music went with it, so the rest has to follow.
        self.drop_lost_selection();
        self.editor.tag = None;
        self.timeline_changed()
    }

    /// Reads what is needed to show the media and the timeline.
    pub(super) fn request_thumbs(&mut self) {
        let Ok(ffmpeg) = self.tool_path(ToolKind::Ffmpeg) else {
            return;
        };
        let edit = &mut self.state.edit;
        let mut wanted = Vec::new();
        for asset in &edit.project.assets {
            if !asset.has_video() || edit.missing.contains(&asset.id) {
                continue;
            }
            let on_timeline = edit
                .project
                .timeline
                .clips
                .iter()
                .any(|c| c.asset == asset.id);
            // One for the list of media, several along the timeline.
            let count = match on_timeline {
                true => ((asset.duration / 2.0).ceil() as usize).clamp(2, MAX_THUMBS),
                false => 1,
            };
            if edit.thumbs.get(&asset.id).map_or(0, Vec::len) >= count {
                continue;
            }
            wanted.push((asset.id, asset.file().to_owned(), asset.duration, count));
        }
        for (id, path, duration, count) in wanted {
            // The list picture stays up until the first new one arrives.
            let slots = edit.thumbs.entry(id).or_default();
            let first = slots.first().cloned().flatten();
            *slots = vec![None; count];
            slots[0] = first;
            self.editor.service.thumbs(ThumbsRequest {
                id,
                path,
                ffmpeg: ffmpeg.clone(),
                duration,
                count,
            });
        }
        // The frames the preview shows of pictures on top, read once.
        let edit = &self.state.edit;
        let pictures: Vec<PicturesRequest> = edit
            .project
            .assets
            .iter()
            .filter(|a| a.is_picture() && !edit.missing.contains(&a.id))
            .filter(|a| !self.editor.pictures_asked.contains(&a.id))
            .filter_map(|a| {
                Some(PicturesRequest {
                    id: a.id,
                    path: a.file().to_owned(),
                    ffmpeg: ffmpeg.clone(),
                    kind: a.kind,
                    duration: a.duration,
                    size: a.size?,
                })
            })
            .collect();
        for request in pictures {
            self.editor.pictures_asked.insert(request.id);
            self.editor.service.pictures(request);
        }
    }

    pub(super) fn on_editor_event(&mut self, event: EditorEvent) -> Update {
        match &event {
            EditorEvent::Imported { id, .. } if self.arrives(*id) => {
                self.arriving(|this| this.take_editor_event(event))
            }
            _ => self.take_editor_event(event),
        }
    }

    fn take_editor_event(&mut self, event: EditorEvent) -> Update {
        match event {
            EditorEvent::Imported { id, path, result } => {
                let importing = &mut self.state.edit.importing;
                let Some(index) = importing.iter().position(|i| i.0 == id) else {
                    return Update::Nothing;
                };
                let (_, place) = importing.remove(index);
                match result {
                    Ok(asset) if matches!(place, Place::Instead(_)) => {
                        let Place::Instead(id) = place else {
                            return Update::Nothing;
                        };
                        self.put_instead(id, asset)
                    }
                    Ok(asset) => {
                        tracing::info!("Edit: added {}", asset.name);
                        // The same file may have been added twice meanwhile.
                        let same = self.known_asset(&asset.path);
                        let media = same.unwrap_or(asset.id);
                        if same.is_none() {
                            // Listed in the order chosen, too.
                            let assets = &mut self.state.edit.project.assets;
                            let at = assets.partition_point(|a| a.id < asset.id);
                            assets.insert(at, asset);
                        }
                        match place {
                            // Files are read side by side; the clips keep the
                            // order the files were chosen in.
                            Place::Append => self.state.edit.held.push((id, media)),
                            place => {
                                self.place(media, place);
                            }
                        }
                        self.place_held();
                        self.request_thumbs();
                        self.edit_changed()
                    }
                    Err(reason) => {
                        // The files chosen after it go on without it; placing
                        // them first keeps the reason shown.
                        self.place_held();
                        self.state.edit.show_new &= !self.state.edit.importing.is_empty();
                        self.edit_error(format!(
                            "{} could not be added: {reason}",
                            file_name_lossy(&path)
                        ))
                    }
                }
            }
            EditorEvent::Thumb {
                id,
                index,
                count,
                frame,
            } => {
                let Some(slots) = self.state.edit.thumbs.get_mut(&id) else {
                    return Update::Nothing;
                };
                // Superseded by a request for more.
                if slots.len() != count {
                    return Update::Nothing;
                }
                if let Some(slot) = slots.get_mut(index) {
                    *slot = Some(Arc::new(frame));
                }
                self.edit_changed()
            }
            EditorEvent::Pictures { id, pictures } => {
                if self.state.edit.project.asset(id).is_none() {
                    return Update::Nothing;
                }
                self.state.edit.pictures.insert(id, Arc::new(pictures));
                self.edit_changed()
            }
            EditorEvent::Progress {
                task,
                text,
                fraction,
            } => {
                if !self.editor.service.is_current(task) {
                    return Update::Nothing;
                }
                self.state.edit.export = Some(fraction);
                self.state.edit.status = text;
                Update::EditPosition
            }
            EditorEvent::Note { task, text } => {
                if self.editor.service.is_current(task) {
                    self.editor.note = Some(text);
                }
                Update::Nothing
            }
            EditorEvent::Exported { task, result } => {
                if !self.editor.service.is_current(task) {
                    return Update::Nothing;
                }
                self.editor.service.finish_export();
                self.state.edit.export = None;
                match result {
                    Ok(output) => {
                        let note = self.editor.note.take();
                        self.state.edit.saved(&output, note.as_deref());
                        tracing::info!("Edit saved: {}", output.display());
                        self.notify(Notice {
                            kind: NoticeKind::Saved,
                            title: "Saved".into(),
                            detail: file_name_lossy(&output),
                            path: Some(output),
                            in_edit: false,
                        });
                        self.edit_changed()
                    }
                    Err(reason) => {
                        tracing::error!("Edit: {reason}");
                        self.problem_elsewhere(&[AppMode::Edit], "The export failed", &reason);
                        self.state.edit.status = format!("Export failed: {reason}");
                        self.state.edit.failed = true;
                        self.edit_changed()
                    }
                }
            }
        }
    }

    /// The name shown when none is typed, and where exports go.
    pub fn edit_output(state: &AppState) -> Option<PathBuf> {
        let project = &state.edit.project;
        let first = project.asset(project.timeline.clips.first()?.asset)?;
        Some(output_beside(state, &first.path).join(export_name(&first.path)))
    }

    fn export_edit(&mut self) -> Update {
        if self.state.edit.export.is_some() {
            return Update::Nothing;
        }
        let Some(mut output) = Self::edit_output(&self.state) else {
            return self.edit_error("Put a video on the timeline first");
        };
        let typed = self.state.edit.output_name.trim().to_owned();
        if !typed.is_empty() {
            if let Err(error) = validate_output_name(&typed) {
                return self.edit_error(error.to_string());
            }
            output.set_file_name(with_mp4(&typed));
        }
        if self.state.edit.project.cuts_out() {
            if let Some(reason) = self.cutout_missing() {
                return self.edit_error(reason);
            }
        }
        self.start_export(output, None)
    }

    /// Renders the timeline, or only `part` of the video, to `output`.
    fn start_export(&mut self, output: PathBuf, part: Option<Id>) -> Update {
        let (ffmpeg, ffprobe) = match (
            self.tool_path(ToolKind::Ffmpeg),
            self.tool_path(ToolKind::Ffprobe),
        ) {
            (Ok(ffmpeg), Ok(ffprobe)) => (ffmpeg, ffprobe),
            (Err(reason), _) | (_, Err(reason)) => return self.edit_error(reason),
        };
        self.check_files();
        self.load_preview();
        if let Some(error) = self.missing_file() {
            return self.edit_error(error);
        }
        self.edit_pause();
        self.editor.note = None;
        tracing::info!("Edit: exporting {}", output.display());
        self.editor.service.export(ExportRequest {
            ffmpeg,
            ffprobe,
            project: self.state.edit.project.clone(),
            fonts: self.state.settings.edit.fonts,
            part,
            output,
        });
        let edit = &mut self.state.edit;
        edit.export = Some(0.0);
        edit.status = "Starting".into();
        edit.failed = false;
        self.edit_changed()
    }

    // ---- preview ----

    pub(super) fn enter_edit(&mut self) {
        let edit = &mut self.state.edit;
        edit.unseen = 0;
        edit.revision += 1;
        self.keep_files();
        self.check_files();
        if self.editor.players.is_none() {
            match (self.editor.factory)() {
                Ok(mut players) => {
                    if let Some(sink) = self.editor.sink.take() {
                        players.preview.set_frame_sink(sink);
                    }
                    players
                        .preview
                        .set_hardware_decoding(self.state.settings.hardware_decoding);
                    self.editor.players = Some(players);
                    self.state.edit.preview_error = None;
                }
                Err(error) => {
                    tracing::warn!("Edit has no preview: {error}");
                    self.state.edit.preview_error = Some(error.to_string());
                }
            }
        }
        self.request_thumbs();
        self.load_preview();
        if std::mem::take(&mut self.editor.hidden) {
            self.preview("show the picture", |p| {
                p.hide_picture(false, false);
                Ok(())
            });
            self.hide_layers(false);
        }
        if std::mem::take(&mut self.editor.resume) && !self.state.edit.playing {
            self.edit_toggle_play();
        }
    }

    /// Left while it plays, the preview plays on, sound only: its picture is
    /// neither drawn nor decoded until Edit is back.
    pub(super) fn leave_edit(&mut self) {
        self.let_go();
        self.state.edit.picking = None;
        if let Some(cutout) = &mut self.cutout {
            cutout.rest();
        }
        if self.state.edit.playing {
            self.preview("hide the picture", |p| {
                p.hide_picture(true, false);
                Ok(())
            });
            self.hide_layers(true);
            self.editor.hidden = true;
        }
    }

    /// Loads the timeline's cuts if they changed.
    fn load_preview(&mut self) {
        if self.state.mode != AppMode::Edit || self.editor.players.is_none() {
            return;
        }
        let edit = &self.state.edit;
        let timeline = &edit.project.timeline;
        // Without its music the pictures can still be shown.
        let missing = timeline
            .clips
            .iter()
            .any(|c| edit.missing.contains(&c.asset));
        let error = self.missing_file().filter(|_| missing);
        let cuts: Vec<SequenceCut> = match &error {
            Some(_) => Vec::new(),
            None => timeline
                .clips
                .iter()
                .filter_map(|c| {
                    Some(SequenceCut {
                        path: edit.project.asset(c.asset)?.file().to_owned(),
                        start: c.start,
                        length: c.end - c.start,
                    })
                })
                .collect(),
        };
        self.state.edit.preview_error = error;
        let changed = cuts != self.editor.sequence;
        if changed {
            let at = self.sequence_position();
            self.editor.sequence = cuts.clone();
            self.editor.last_error = None;
            if cuts.is_empty() {
                self.state.edit.playing = false;
                self.preview("stop", |p| p.stop());
            } else {
                // The right look from the first frame on.
                self.apply_preview();
                self.preview("load", |p| p.load_sequence(&cuts, at));
                self.editor.expected = Some((at, Instant::now()));
                if self.state.edit.playing {
                    self.preview("play", |p| p.play());
                }
            }
        }
        self.apply_preview();
        self.load_music();
        if changed && self.state.edit.playing {
            self.sync_music();
        }
        if !self.state.edit.playing {
            self.preview_music("pause", |p| p.pause());
        }
    }

    /// Just before the end, where there still is a picture.
    fn sequence_position(&self) -> f64 {
        let timeline = &self.state.edit.project.timeline;
        let total: f64 = timeline.clips.iter().map(|c| c.end - c.start).sum();
        timeline
            .to_sequence(self.state.edit.picture())
            .min(total - 0.05)
            .max(0.0)
    }

    fn load_music(&mut self) {
        let edit = &self.state.edit;
        let path = edit.project.timeline.music.as_ref().and_then(|music| {
            let asset = edit.project.asset(music.asset)?;
            (!edit.missing.contains(&asset.id)).then(|| asset.file().to_owned())
        });
        if path == self.editor.music {
            return;
        }
        self.editor.music = path.clone();
        match path {
            Some(path) => {
                let at = self.music_position();
                self.preview_music("load music", |p| p.load_loop(&path, at));
                if self.state.edit.playing {
                    self.preview_music("play music", |p| p.play());
                }
            }
            None => self.preview_music("stop music", |p| p.stop()),
        }
    }

    fn music_position(&self) -> f64 {
        let edit = &self.state.edit;
        let music = edit.project.timeline.music.as_ref();
        let duration = music
            .and_then(|m| edit.project.asset(m.asset))
            .map_or(0.0, |a| a.duration);
        if duration > 0.0 {
            edit.position % duration
        } else {
            0.0
        }
    }

    fn sync_music(&mut self) {
        if self.editor.music.is_none() {
            return;
        }
        if let Ok(at) = Timecode::from_secs_f64(self.music_position()) {
            self.preview_music("seek music", |p| p.seek(at));
        }
        self.preview_music("play music", |p| p.play());
    }

    /// Speed, loudness and look at the playhead.
    fn apply_preview(&mut self) {
        if self.editor.players.is_none() {
            return;
        }
        let edit = &self.state.edit;
        let timeline = &edit.project.timeline;
        let gain = edit.gain();
        let mut sheet = edit.sheet;
        let mut next = match timeline.locate(edit.position) {
            Some((index, at)) => {
                let clip = &timeline.clips[index];
                let whole = edit.picking.is_some();
                // The hook's moments don't fade, as in the export.
                let fade = match edit.hook_playing {
                    Some(_) => 1.0,
                    None => clip.fade_level(at),
                };
                let drawn = edit
                    .project
                    .preview_filter(index, edit.full_screen, whole)
                    .unwrap_or_default();
                sheet = drawn.1;
                Applied {
                    speed: clip.speed,
                    gain: gain * clip.volume * fade,
                    filter: drawn.0,
                    music_gain: self.editor.applied.music_gain,
                }
            }
            None => self.editor.applied.clone(),
        };
        if let Some(music) = &timeline.music {
            let left = timeline.length() - edit.position;
            let fade = match music.fade_out {
                true => (left / MUSIC_FADE).clamp(0.0, 1.0),
                false => 1.0,
            };
            next.music_gain = gain * music.volume * fade;
        }
        self.state.edit.sheet = sheet;
        let before = std::mem::replace(&mut self.editor.applied, next.clone());
        if before.filter != next.filter {
            self.preview("change the look", |p| p.set_video_filter(&next.filter));
        }
        if before.speed != next.speed {
            self.preview("change the speed", |p| p.set_speed(next.speed));
        }
        if before.gain != next.gain {
            self.preview("change the volume", |p| p.set_gain(next.gain));
        }
        if before.music_gain != next.music_gain {
            self.preview_music("change the volume", |p| p.set_gain(next.music_gain));
        }
        self.sync_layers();
    }

    /// Keeps each video on top in step with the playhead: still where it
    /// is, playing where it plays, heard only while it shows.
    fn sync_layers(&mut self) {
        let Some(players) = &mut self.editor.players else {
            return;
        };
        let edit = &self.state.edit;
        let (t, picture) = (edit.position, edit.picture());
        let gain = edit.gain();
        // Nothing is on top while the hook plays, as in the export.
        let hook = edit.hook_playing.is_some();
        let wanted: Vec<(Id, PathBuf, f64, bool, f64)> = edit
            .project
            .timeline
            .layers
            .iter()
            .filter_map(|layer| {
                let asset = edit.project.asset(layer.asset)?;
                // A part of the video is of the video's own picture.
                if layer.part.is_some()
                    || asset.kind != AssetKind::Video
                    || edit.missing.contains(&asset.id)
                {
                    return None;
                }
                let shows = !hook && layer.shows_at(t);
                let heard = if asset.has_audio && shows {
                    gain * layer.volume
                } else {
                    0.0
                };
                Some((
                    layer.id,
                    asset.file().to_owned(),
                    layer.file_time(picture, asset),
                    shows,
                    heard,
                ))
            })
            .collect();
        let layers = &mut self.editor.layers;
        layers.retain(|id, player| wanted.iter().any(|w| w.0 == *id && w.1 == player.path));
        for (id, path, at, shows, heard) in wanted {
            let layer = match layers.entry(id) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let Some(make) = players.layer.as_mut() else {
                        return;
                    };
                    let mut player = match make() {
                        Ok(player) => player,
                        Err(error) => {
                            // Once: it would fail the same way at every frame.
                            tracing::warn!("Videos on top cannot be previewed: {error}");
                            players.layer = None;
                            return;
                        }
                    };
                    if let Some(sinks) = &self.editor.layer_sinks {
                        player.set_frame_sink(sinks(id));
                    }
                    player.set_hardware_decoding(self.state.settings.hardware_decoding);
                    if self.editor.hidden {
                        player.hide_picture(true, false);
                    }
                    if let Err(error) = player.load(&path) {
                        tracing::error!("Edit could not load a video on top: {error}");
                    }
                    entry.insert(LayerPlayer {
                        player,
                        path,
                        at: None,
                        playing: false,
                        gain: -1.0,
                        sent: None,
                        error: None,
                    })
                }
            };
            match layer.follow(edit.playing && shows, at, heard) {
                Ok(()) => layer.error = None,
                Err(error) => {
                    let error = error.to_string();
                    if layer.error.as_ref() != Some(&error) {
                        tracing::error!("Edit could not move a video on top: {error}");
                        layer.error = Some(error);
                    }
                }
            }
        }
    }

    fn hide_layers(&mut self, hidden: bool) {
        for layer in self.editor.layers.values_mut() {
            layer.player.hide_picture(hidden, false);
        }
    }

    fn preview(
        &mut self,
        what: &str,
        command: impl FnOnce(&mut dyn PlaybackBackend) -> Result<(), PlaybackError>,
    ) {
        if let Some(players) = &mut self.editor.players {
            if let Err(error) = command(players.preview.as_mut()) {
                tracing::error!("Edit could not {what}: {error}");
            }
        }
    }

    fn preview_music(
        &mut self,
        what: &str,
        command: impl FnOnce(&mut dyn PlaybackBackend) -> Result<(), PlaybackError>,
    ) {
        let music = self.editor.players.as_mut().and_then(|p| p.music.as_mut());
        if let Some(player) = music {
            if let Err(error) = command(player.as_mut()) {
                tracing::error!("Edit could not {what}: {error}");
            }
        }
    }

    fn edit_toggle_play(&mut self) -> Update {
        self.state.edit.flash_at = None;
        if self.state.edit.hook_playing.take().is_some() {
            // The clip's fades again.
            self.apply_preview();
        }
        if self.state.edit.playing {
            self.edit_pause();
            return self.edit_changed();
        }
        if self.editor.sequence.is_empty() || self.state.edit.picking.is_some() {
            return Update::Nothing;
        }
        if self.state.edit.position >= self.state.edit.project.timeline.length() - 0.06 {
            self.edit_seek(0.0);
        }
        self.state.edit.playing = true;
        self.pause_for_edit();
        self.preview("play", |p| p.play());
        self.sync_music();
        self.sync_layers();
        self.edit_changed()
    }

    /// Another page's video starts playing.
    pub(super) fn edit_pause_for_another(&mut self) {
        if self.state.edit.playing {
            self.editor.resume = true;
        }
        self.edit_pause();
    }

    pub(super) fn edit_pause(&mut self) {
        if std::mem::take(&mut self.state.edit.playing) {
            self.preview("pause", |p| p.pause());
            self.preview_music("pause", |p| p.pause());
            self.sync_layers();
            self.state.edit.revision += 1;
        }
    }

    pub(super) fn edit_seek(&mut self, t: f64) -> Update {
        if !t.is_finite() {
            return Update::Nothing;
        }
        let edit = &mut self.state.edit;
        edit.hook_playing = None;
        edit.flash_at = None;
        self.jump(t);
        if self.state.edit.playing && !self.editor.sequence.is_empty() {
            self.sync_music();
        }
        Update::EditPosition
    }

    /// Puts the playhead, and the preview, at `t`; the music is left alone.
    fn jump(&mut self, t: f64) {
        let edit = &mut self.state.edit;
        edit.position = t.clamp(0.0, edit.project.timeline.length());
        self.editor.tag = None;
        if self.editor.sequence.is_empty() {
            return;
        }
        self.apply_preview();
        let at = self.sequence_position();
        if let Ok(time) = Timecode::from_secs_f64(at) {
            self.preview("seek", |p| p.seek(time));
            self.editor.expected = Some((at, Instant::now()));
        }
    }

    pub(super) fn on_edit_playback(&mut self, event: PlaybackEvent) -> Update {
        match event {
            PlaybackEvent::Position(at) => {
                let at = at.as_secs_f64();
                if let Some((target, since)) = self.editor.expected {
                    if (at - target).abs() > SEEK_TOLERANCE && since.elapsed() < SEEK_TIMEOUT {
                        return Update::Nothing;
                    }
                    self.editor.expected = None;
                }
                // While paused the playhead is exactly where it was put.
                if !self.state.edit.playing || self.editor.sequence.is_empty() {
                    return Update::Nothing;
                }
                let position = self.state.edit.project.timeline.from_sequence(at);
                if position == self.state.edit.position {
                    return Update::Nothing;
                }
                self.state.edit.position = position;
                self.apply_preview();
                self.follow_hook(false).unwrap_or(Update::EditPosition)
            }
            PlaybackEvent::EndReached(true)
                if self.state.edit.playing && self.editor.expected.is_none() =>
            {
                if let Some(update) = self.follow_hook(true) {
                    return update;
                }
                self.edit_pause();
                self.state.edit.position = self.state.edit.project.timeline.length();
                self.edit_changed()
            }
            PlaybackEvent::Error(message) => {
                // Once: every further seek would fail the same way.
                if self.editor.last_error.as_ref() != Some(&message) {
                    tracing::error!("Edit preview: {message}");
                    self.editor.last_error = Some(message);
                }
                if self.check_files() {
                    self.load_preview();
                    return self.edit_changed();
                }
                Update::Nothing
            }
            _ => Update::Nothing,
        }
    }
}

/// A name typed for a video, with its ending.
pub(super) fn with_mp4(typed: &str) -> String {
    match typed.to_ascii_lowercase().strip_suffix(".mp4") {
        Some(stem) if !stem.is_empty() => typed.to_owned(),
        _ => format!("{typed}.mp4"),
    }
}

/// The folder exports go to: the one chosen, or the file's own.
pub(super) fn output_beside(state: &AppState, file: &Path) -> PathBuf {
    let chosen = state.settings.output.directory.clone();
    chosen
        .or_else(|| file.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

/// Changes the item with `id`; whether there is one.
fn change<T: HasId>(items: &mut [T], id: Id, set: impl FnOnce(&mut T)) -> bool {
    match items.iter_mut().find(|item| item.id() == id) {
        Some(item) => {
            set(item);
            true
        }
        None => false,
    }
}

trait HasId {
    fn id(&self) -> Id;
}
impl HasId for EditClip {
    fn id(&self) -> Id {
        self.id
    }
}
impl HasId for TextItem {
    fn id(&self) -> Id {
        self.id
    }
}
impl HasId for Layer {
    fn id(&self) -> Id {
        self.id
    }
}
impl HasId for BlurBox {
    fn id(&self) -> Id {
        self.id
    }
}

/// Whether `action` goes on with the typing in text `id`'s box: what
/// changes that text, or picks it again.
fn keeps_typing(action: &EditAction, id: Id) -> bool {
    use EditAction as A;
    match action {
        A::TypeText(text, _)
        | A::StartTyping(text)
        | A::MoveText(text, ..)
        | A::SizeText(text, ..)
        | A::TimeText(text, ..)
        | A::Select(Selected::Text(text)) => *text == id,
        A::SetTextColor(_) | A::SetTextStyle(_) | A::SetVolume(_) | A::ToggleMute => true,
        A::Zoom(_) | A::OutputNameEdited(_) => true,
        // Its block on the timeline.
        A::Grab(item, ..) => *item == Timed::Text(id),
        A::DragTo { .. } | A::Drop | A::CancelDrag => true,
        _ => false,
    }
}

/// Whether `action` leaves what is dragged on the timeline in the hand:
/// anything else done lets go of it first.
fn keeps_drag(action: &EditAction) -> bool {
    use EditAction as A;
    matches!(
        action,
        A::DragTo { .. } | A::Drop | A::CancelDrag | A::Zoom(_) | A::SetVolume(_) | A::ToggleMute
    )
}

/// Edit starts empty: nothing is kept from an earlier session.
pub(super) fn editor_state() -> EditorState {
    EditorState::new(EditProject::default())
}
