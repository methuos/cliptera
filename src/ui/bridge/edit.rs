//! Edit: its callbacks, and what of its state the window shows.

use crate::ui::i18n::Translate;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use slint::{Color, SharedString};

use super::*;
use crate::app::editor::{EditAction, EditParam, EditorState, Selected};
use crate::app::state::{AppMode, AppState};
use crate::domain::editor::{
    Aspect, AssetKind, EditClip, Entrance, Filter, Fit, Id, Quality, TextStyle, HOOK_ADVISED,
    HOOK_ENTRANCE, LETTERS, TEXT_COLORS,
};
use crate::domain::fonts::Fonts;
use crate::services::editor::Pictures;
use crate::ui::generated as ui;
use ui::{EditChoice, EditCommand, EditKind, EditNumber, EditUi};

/// The models are kept and changed row by row: replacing one would end the
/// drag going on in it.
pub(super) struct EditModels {
    assets: Rc<VecModel<ui::EditAssetView>>,
    clips: Rc<VecModel<ui::EditClipView>>,
    texts: Rc<VecModel<ui::EditTextView>>,
    overlays: Rc<VecModel<ui::EditOverlayView>>,
    moments: Rc<VecModel<ui::EditMomentView>>,
    layers: Rc<VecModel<ui::EditLayerView>>,
    on_top: Rc<VecModel<ui::EditOnTopView>>,
    images: RefCell<HashMap<usize, (Arc<VideoFrame>, Image)>>,
    /// The frames of pictures on top, by their frames and number.
    pictures: RefCell<PictureImages>,
    /// Revision last shown.
    shown: Cell<Option<u64>>,
}

impl EditModels {
    /// Shows the whole project again next time, as in another language.
    pub(super) fn forget_shown(&self) {
        self.shown.set(None);
    }
}

impl Default for EditModels {
    fn default() -> Self {
        Self {
            assets: Rc::default(),
            clips: Rc::default(),
            texts: Rc::default(),
            overlays: Rc::default(),
            moments: Rc::default(),
            layers: Rc::default(),
            on_top: Rc::default(),
            images: RefCell::default(),
            pictures: RefCell::default(),
            shown: Cell::new(None),
        }
    }
}

/// Images made from the frames of pictures on top: by their frames and
/// number, with the frames they were made from.
type PictureImages = HashMap<(usize, usize), (Arc<Pictures>, Image)>;

thread_local! {
    /// The newest frame of each video on top, from its player.
    static LAYER_FRAMES: RefCell<HashMap<Id, Image>> = RefCell::default();
}

/// Where the frames of a video on top go: shown on the preview, and kept
/// for when it shows again. Only the newest frame waits to be shown.
pub(super) fn layer_sinks(window: slint::Weak<AppWindow>) -> crate::app::controller::LayerSinks {
    Box::new(move |id| {
        let window = window.clone();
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
                let image = Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                    &frame.rgba,
                    frame.width,
                    frame.height,
                ));
                LAYER_FRAMES.with(|frames| frames.borrow_mut().insert(id, image.clone()));
                let shown = window.global::<EditUi>().get_on_top();
                for row in 0..shown.row_count() {
                    if let Some(mut item) = shown.row_data(row).filter(|i| i.id == id as i32) {
                        item.picture = image.clone();
                        item.has_picture = true;
                        shown.set_row_data(row, item);
                    }
                }
            });
        })
    })
}

/// Makes `model` hold `rows`, keeping the elements of rows that stay.
pub(super) fn update<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    while model.row_count() > rows.len() {
        model.remove(model.row_count() - 1);
    }
    for (i, row) in rows.into_iter().enumerate() {
        if i >= model.row_count() {
            model.push(row);
        } else if model.row_data(i).as_ref() != Some(&row) {
            model.set_row_data(i, row);
        }
    }
}

fn index_of<T: PartialEq>(all: &[T], value: T) -> i32 {
    all.iter().position(|v| *v == value).unwrap_or(0) as i32
}

/// `95.25` → `1:35.2`
pub(super) fn clock(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0 + 1e-6).floor() as u64;
    let (s, d) = (tenths / 10, tenths % 10);
    if s >= 3600 {
        format!("{}:{:02}:{:02}.{d}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}.{d}", s / 60, s % 60)
    }
}

fn rgb(value: u32) -> Color {
    Color::from_argb_encoded(0xff00_0000 | value)
}

fn clip_note(clip: &EditClip) -> String {
    let mut notes = Vec::new();
    if clip.speed != 1.0 {
        notes.push(format!("{}×", (clip.speed * 100.0).round() / 100.0));
    }
    if clip.volume == 0.0 {
        notes.push("muted".to_owned());
    }
    notes.join(" ")
}

/// What Edit's open dialog is for.
#[derive(Debug, Clone, Copy)]
enum Picked {
    Media,
    Music,
    Layers,
}

impl Bridge {
    pub(super) fn connect_edit(self: &Rc<Self>, window: &AppWindow) {
        let ui = window.global::<EditUi>();
        ui.set_assets(ModelRc::from(self.edit.assets.clone()));
        ui.set_clips(ModelRc::from(self.edit.clips.clone()));
        ui.set_texts(ModelRc::from(self.edit.texts.clone()));
        ui.set_overlays(ModelRc::from(self.edit.overlays.clone()));
        ui.set_moments(ModelRc::from(self.edit.moments.clone()));
        ui.set_layers(ModelRc::from(self.edit.layers.clone()));
        ui.set_on_top(ModelRc::from(self.edit.on_top.clone()));
        let colors: Vec<Color> = TEXT_COLORS.iter().map(|c| rgb(*c)).collect();
        ui.set_text_colors(ModelRc::new(VecModel::from(colors)));
        ui.on_clock(|seconds| {
            let text = clock(f64::from(seconds));
            // Ruler labels: tenths only where they differ.
            SharedString::from(text.strip_suffix(".0").unwrap_or(&text))
        });

        let bridge = self.clone();
        ui.on_do(move |command| bridge.edit_action(command_action(command)));
        let bridge = self.clone();
        ui.on_set_number(move |number, value| {
            let param = match number {
                EditNumber::Speed => EditParam::Speed,
                EditNumber::Volume => EditParam::Volume,
                EditNumber::Brightness => EditParam::Brightness,
                EditNumber::Contrast => EditParam::Contrast,
                EditNumber::Saturation => EditParam::Saturation,
                EditNumber::FadeIn => EditParam::FadeIn,
                EditNumber::FadeOut => EditParam::FadeOut,
                EditNumber::TextSize => EditParam::TextSize,
                EditNumber::MusicVolume => EditParam::MusicVolume,
                EditNumber::LayerSize => EditParam::LayerSize,
                EditNumber::LayerVolume => EditParam::LayerVolume,
                EditNumber::LayerOpacity => EditParam::LayerOpacity,
            };
            bridge.edit_action(EditAction::Set(param, f64::from(value)));
        });
        let bridge = self.clone();
        ui.on_set_choice(move |choice, index| {
            if let Some(action) = choice_action(choice, index) {
                bridge.edit_action(action);
            }
        });
        let bridge = self.clone();
        ui.on_add_files(move || bridge.show_edit_dialog(Picked::Media));
        let bridge = self.clone();
        ui.on_add_music(move || bridge.show_edit_dialog(Picked::Music));
        let bridge = self.clone();
        ui.on_add_layers(move || bridge.show_edit_dialog(Picked::Layers));
        let bridge = self.clone();
        ui.on_place(move |id| bridge.edit_action(EditAction::Place(id as Id)));
        let bridge = self.clone();
        ui.on_place_layer(move |id| bridge.edit_action(EditAction::PlaceLayer(id as Id)));
        let bridge = self.clone();
        ui.on_move_layer(move |id, x, y, size| {
            bridge.edit_action(EditAction::MoveLayer(
                id as Id,
                f64::from(x),
                f64::from(y),
                f64::from(size),
            ))
        });
        let bridge = self.clone();
        ui.on_time_layer(move |id, start, end| {
            bridge.edit_action(EditAction::TimeLayer(
                id as Id,
                f64::from(start),
                f64::from(end),
            ))
        });
        let bridge = self.clone();
        ui.on_remove_asset(move |id| bridge.edit_action(EditAction::RemoveAsset(id as Id)));
        let bridge = self.clone();
        ui.on_select(move |kind, id| {
            bridge.edit_action(EditAction::Select(match kind {
                EditKind::None => Selected::Nothing,
                EditKind::Clip => Selected::Clip(id as Id),
                EditKind::Text => Selected::Text(id as Id),
                EditKind::Music => Selected::Music,
                EditKind::Moment => Selected::Moment(id as Id),
                EditKind::Layer => Selected::Layer(id as Id),
            }))
        });
        let bridge = self.clone();
        ui.on_seek(move |t| bridge.edit_action(EditAction::Seek(f64::from(t))));
        let bridge = self.clone();
        ui.on_set_volume(move |v| bridge.edit_action(EditAction::SetVolume(v)));
        let bridge = self.clone();
        ui.on_set_zoom(move |z| bridge.edit_action(EditAction::Zoom(z)));
        let bridge = self.clone();
        ui.on_move_clip(move |id, t| {
            bridge.edit_action(EditAction::MoveClip(id as Id, f64::from(t)))
        });
        let bridge = self.clone();
        ui.on_trim_clip(move |id, start, end| {
            bridge.edit_action(EditAction::Trim(id as Id, f64::from(start), f64::from(end)))
        });
        let bridge = self.clone();
        ui.on_move_text(move |id, x, y| {
            bridge.edit_action(EditAction::MoveText(id as Id, f64::from(x), f64::from(y)))
        });
        let bridge = self.clone();
        ui.on_time_text_item(move |id, start, end| {
            bridge.edit_action(EditAction::TimeText(
                id as Id,
                f64::from(start),
                f64::from(end),
            ))
        });
        let bridge = self.clone();
        ui.on_add_to_hook(move |from, to| {
            bridge.edit_action(EditAction::AddToHook(f64::from(from), f64::from(to)))
        });
        let bridge = self.clone();
        ui.on_place_moment(move |id, at, reach| {
            bridge.edit_action(EditAction::PlaceMoment(
                id as Id,
                f64::from(at),
                f64::from(reach),
            ))
        });
        let bridge = self.clone();
        ui.on_text_edited(move |text| bridge.edit_action(EditAction::SetText(text.to_string())));
        let bridge = self.clone();
        ui.on_name_edited(move |text| {
            bridge.edit_action(EditAction::OutputNameEdited(text.to_string()))
        });
    }

    fn edit_action(&self, action: EditAction) {
        self.dispatch(Action::Edit(action));
    }

    fn show_edit_dialog(self: &Rc<Self>, kind: Picked) {
        if self.dialog_open.replace(true) {
            return;
        }
        let bridge = self.clone();
        let spawned = slint::spawn_local(async move {
            let picked = match bridge.window.upgrade() {
                Some(window) => match kind {
                    Picked::Music => dialogs::pick_music(window.window()).await,
                    Picked::Media => dialogs::pick_videos(window.window()).await,
                    Picked::Layers => dialogs::pick_layers(window.window()).await,
                },
                None => Vec::new(),
            };
            bridge.dialog_open.set(false);
            if picked.is_empty() {
                return;
            }
            bridge.edit_action(match kind {
                Picked::Media => EditAction::AddFiles(picked),
                Picked::Layers => EditAction::AddLayers(picked),
                Picked::Music => match picked.into_iter().next() {
                    Some(path) => EditAction::AddMusic(path),
                    None => return,
                },
            });
        });
        if let Err(err) = spawned {
            self.dialog_open.set(false);
            tracing::error!("Could not show the open dialog: {err}");
        }
    }

    /// Shows what changed in Edit. Cheap when nothing did.
    pub(super) fn sync_edit(&self, window: &AppWindow, position: bool) {
        let controller = self.controller.borrow();
        let state = controller.state();
        let ui = window.global::<EditUi>();
        // Counted on every page, shown in full only on its own; opening it
        // counts as a change.
        ui.set_unseen(state.edit.unseen as i32);
        if state.mode != AppMode::Edit {
            return;
        }
        let revision = Some(state.edit.revision);
        let changed = self.edit.shown.replace(revision) != revision;
        if changed {
            self.sync_edit_timeline(&ui, state);
        }
        if changed || position {
            self.sync_edit_position(&ui, &state.edit, state.settings.edit.fonts);
        }
    }

    fn sync_edit_timeline(&self, ui: &EditUi, state: &AppState) {
        let edit = &state.edit;
        let project = &edit.project;
        let timeline = &project.timeline;
        let mut images = HashMap::new();
        let mut image = |frame: &Arc<VideoFrame>| -> Image {
            let key = Arc::as_ptr(frame) as usize;
            let old = self.edit.images.borrow().get(&key).map(|(_, i)| i.clone());
            let image = old.unwrap_or_else(|| {
                Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                    &frame.rgba,
                    frame.width,
                    frame.height,
                ))
            });
            images.insert(key, (frame.clone(), image.clone()));
            image
        };

        let assets = project
            .assets
            .iter()
            .rev()
            .map(|asset| {
                let frame = edit
                    .thumbs
                    .get(&asset.id)
                    .and_then(|all| all.iter().flatten().next());
                let length = clock(asset.duration);
                ui::EditAssetView {
                    id: asset.id as i32,
                    name: asset.name.as_str().into(),
                    detail: match (asset.kind, asset.size) {
                        (AssetKind::Image, Some((w, h))) => format!("Picture  {w}×{h}"),
                        (AssetKind::Gif, Some((w, h))) => format!("GIF  {length}  {w}×{h}"),
                        (_, Some((w, h))) => format!("{length}  {w}×{h}"),
                        (_, None) => format!("{length}  sound"),
                    }
                    .tr(),
                    has_picture: frame.is_some(),
                    picture: frame.map(&mut image).unwrap_or_default(),
                    audio: !asset.has_video(),
                    still: asset.is_picture(),
                    used: edit.is_used(asset.id),
                    missing: edit.missing.contains(&asset.id),
                }
            })
            .collect();
        update(&self.edit.assets, assets);

        let clips = timeline
            .clips
            .iter()
            .zip(timeline.starts())
            .map(|(clip, start)| {
                let asset = project.asset(clip.asset);
                let duration = asset.map_or(0.0, |a| a.duration);
                let (fade_in, fade_out) = clip.fades();
                let frames = edit.thumbs.get(&clip.asset).map(Vec::as_slice);
                let thumbs: Vec<Image> = clip_frames(clip, duration, frames.unwrap_or_default())
                    .map(&mut image)
                    .collect();
                ui::EditClipView {
                    id: clip.id as i32,
                    name: asset.map_or("", |a| a.name.as_str()).into(),
                    start: start as f32,
                    length: clip.length() as f32,
                    room_before: (clip.start / clip.speed) as f32,
                    room_after: ((duration - clip.end).max(0.0) / clip.speed) as f32,
                    thumbs: ModelRc::new(VecModel::from(thumbs)),
                    note: clip_note(clip).into(),
                    fade_in: fade_in as f32,
                    fade_out: fade_out as f32,
                    selected: edit.selected == Selected::Clip(clip.id),
                    missing: edit.missing.contains(&clip.asset),
                }
            })
            .collect();
        update(&self.edit.clips, clips);

        // The intro's moments packed from the start, in their order; those
        // only picked under their parts.
        let mut intro = 0.0;
        let mut number = 0;
        let moments = timeline
            .hook
            .iter()
            .filter_map(|moment| {
                let (from, to) = timeline.moment_span(moment)?;
                let start = if moment.placed {
                    number += 1;
                    intro += to - from;
                    intro - (to - from)
                } else {
                    from
                };
                Some(ui::EditMomentView {
                    id: moment.id as i32,
                    number: if moment.placed { number } else { 0 },
                    start: start as f32,
                    from: from as f32,
                    length: (to - from) as f32,
                    placed: moment.placed,
                    selected: edit.selected == Selected::Moment(moment.id),
                })
            })
            .collect();
        update(&self.edit.moments, moments);
        ui.set_hook(hook_view(edit));
        let rows = timeline.layer_rows();
        let layers = timeline
            .layers
            .iter()
            .zip(&rows)
            .map(|(layer, row)| {
                let asset = project.asset(layer.asset);
                let frame = edit
                    .thumbs
                    .get(&layer.asset)
                    .and_then(|all| all.iter().flatten().next());
                // A video can't be pulled past its file's start or end; a
                // picture can last as long as wanted.
                let (before, after) = match asset {
                    Some(a) if a.kind == AssetKind::Video => (
                        layer.from.min(layer.start),
                        (a.duration - layer.from - layer.length()).max(0.0),
                    ),
                    _ => (layer.start, 24.0 * 3600.0),
                };
                ui::EditLayerView {
                    id: layer.id as i32,
                    name: asset.map_or("", |a| a.name.as_str()).into(),
                    start: layer.start as f32,
                    end: layer.end as f32,
                    row: *row as i32,
                    room_before: before as f32,
                    room_after: after as f32,
                    has_picture: frame.is_some(),
                    picture: frame.map(&mut image).unwrap_or_default(),
                    selected: edit.selected == Selected::Layer(layer.id),
                    missing: edit.missing.contains(&layer.asset),
                }
            })
            .collect();
        update(&self.edit.layers, layers);
        ui.set_layer_rows(rows.iter().max().map_or(0, |m| *m as i32 + 1));
        *self.edit.images.borrow_mut() = images;

        let rows = timeline.text_rows();
        let texts = timeline
            .texts
            .iter()
            .zip(&rows)
            .map(|(text, row)| ui::EditTextView {
                id: text.id as i32,
                text: text.text.as_str().into(),
                start: text.start as f32,
                end: text.end as f32,
                row: *row as i32,
                selected: edit.selected == Selected::Text(text.id),
            })
            .collect();
        update(&self.edit.texts, texts);
        ui.set_text_rows(rows.iter().max().map_or(0, |m| *m as i32 + 1));

        ui.set_importing(edit.importing.len() as i32);

        ui.set_music(match &timeline.music {
            Some(music) => ui::EditMusicView {
                active: true,
                name: project
                    .asset(music.asset)
                    .map_or("", |a| a.name.as_str())
                    .into(),
                volume: music.volume as f32,
                fade_out: music.fade_out,
                selected: edit.selected == Selected::Music,
            },
            None => ui::EditMusicView::default(),
        });

        let mut kind = EditKind::None;
        match edit.selected {
            Selected::Clip(id) => {
                if let Some(clip) = project.clip(id) {
                    kind = EditKind::Clip;
                    ui.set_clip(ui::EditClipProps {
                        name: project
                            .asset(clip.asset)
                            .map_or("", |a| a.name.as_str())
                            .into(),
                        speed: clip.speed as f32,
                        volume: clip.volume as f32,
                        filter: index_of(&Filter::ALL, clip.filter),
                        brightness: clip.brightness as f32,
                        contrast: clip.contrast as f32,
                        saturation: clip.saturation as f32,
                        fade_in: clip.fade_in as f32,
                        fade_out: clip.fade_out as f32,
                    });
                }
            }
            Selected::Text(id) => {
                if let Some(text) = project.text(id) {
                    kind = EditKind::Text;
                    ui.set_text(ui::EditTextProps {
                        text: text.text.as_str().into(),
                        size: text.size as f32,
                        color: rgb(text.rgb()),
                        // Typed in Settings, rather than one of the colours.
                        custom: !TEXT_COLORS.contains(&text.rgb()),
                        style: index_of(&TextStyle::ALL, text.style),
                    });
                }
            }
            Selected::Layer(id) => {
                if let Some(layer) = project.layer(id) {
                    kind = EditKind::Layer;
                    let asset = project.asset(layer.asset);
                    ui.set_layer(ui::EditLayerProps {
                        name: asset.map_or("", |a| a.name.as_str()).into(),
                        sound: asset.is_some_and(|a| a.has_audio && !a.is_picture()),
                        size: layer.size as f32,
                        volume: layer.volume as f32,
                        opacity: layer.opacity as f32,
                    });
                }
            }
            Selected::Music if timeline.music.is_some() => kind = EditKind::Music,
            Selected::Moment(id) if timeline.hook.iter().any(|m| m.id == id) => {
                kind = EditKind::Moment
            }
            _ => {}
        }
        ui.set_kind(kind);
        ui.set_text_revision(edit.text_revision as i32);

        ui.set_aspect(index_of(&Aspect::ALL, timeline.aspect));
        ui.set_fit(index_of(&Fit::ALL, timeline.fit));
        ui.set_quality(index_of(&Quality::ALL, timeline.quality));
        let (w, h) = project.canvas();
        ui.set_canvas_text(
            match timeline.clips.is_empty() {
                true => String::new(),
                false => format!(
                    "Exports {w}×{h} at {} fps",
                    (project.frame_rate().as_f64() * 100.0).round() / 100.0
                ),
            }
            .tr(),
        );
        let (pw, ph) = project.preview_canvas(false);
        ui.set_canvas_aspect(pw as f32 / ph as f32);
        ui.set_output_name(edit.output_name.as_str().into());
        let output = AppController::edit_output(state);
        ui.set_output_placeholder(
            output
                .as_deref()
                .and_then(|p| p.file_name())
                .map_or("edit.mp4".into(), |name| {
                    name.to_string_lossy().into_owned()
                })
                .into(),
        );

        ui.set_total(timeline.length() as f32);
        ui.set_playing(edit.playing);
        ui.set_volume(edit.volume);
        ui.set_muted(edit.muted);
        ui.set_zoom(edit.zoom);
        ui.set_full_screen(edit.full_screen);
        ui.set_can_undo(!edit.undo.is_empty());
        ui.set_can_redo(!edit.redo.is_empty());
        ui.set_can_export(edit.can_export());
        ui.set_failed(edit.failed);
        if timeline.clips.is_empty() || edit.preview_error.is_some() {
            // Never show a frame of what is no longer there.
            ui.set_has_frame(false);
        }
        ui.set_preview_text(crate::ui::i18n::tr(preview_text(edit)));
    }

    /// Texts are shown in `fonts`, as they are exported.
    fn sync_edit_position(&self, ui: &EditUi, edit: &EditorState, fonts: Fonts) {
        let timeline = &edit.project.timeline;
        let t = edit.position;
        ui.set_position(t as f32);
        ui.set_time_text(format!("{} / {}", clock(t), clock(timeline.length())).into());
        let shade = timeline.locate(t).map_or(0.0, |(index, at)| {
            1.0 - timeline.clips[index].fade_level(at)
        });
        ui.set_shade(shade as f32);
        // The flash of a jump while the hook plays.
        let flash = edit.flash_at.filter(|_| edit.playing).map_or(0.0, |from| {
            let entrance = Entrance {
                length: HOOK_ENTRANCE,
            };
            if t >= from {
                entrance.cover(t - from)
            } else {
                0.0
            }
        });
        ui.set_flash(flash as f32);
        let badge = match edit.hook_playing {
            Some(index) => format!("HOOK  {} / {}", index + 1, timeline.intro().count()),
            None => String::new(),
        };
        ui.set_hook_badge(crate::ui::i18n::tr(badge));
        // The end of the video shows its last moment.
        let at = t.min(timeline.length() - 0.02);
        let overlays = timeline
            .texts
            .iter()
            .filter(|text| text.start <= at && at < text.end)
            .map(|text| {
                let face = fonts.face_for(&text.text);
                ui::EditOverlayView {
                    id: text.id as i32,
                    text: text.text.as_str().into(),
                    x: text.x as f32,
                    y: text.y as f32,
                    letters: (text.size * LETTERS) as f32,
                    family: face.family.into(),
                    em: (1.0 / face.letter) as f32,
                    color: rgb(text.rgb()),
                    back: rgb(text.back()),
                    style: index_of(&TextStyle::ALL, text.style),
                    selected: edit.selected == Selected::Text(text.id),
                }
            })
            .collect();
        update(&self.edit.overlays, overlays);
        self.sync_on_top(edit, at);
        ui.set_exporting(edit.export.is_some());
        ui.set_progress(edit.export.unwrap_or(0.0));
        ui.set_status(crate::ui::i18n::tr(edit.status.as_str()));
        let output = edit.saved_output().map(|path| path.display().to_string());
        ui.set_saved_path(output.unwrap_or_default().into());
    }
}

impl Bridge {
    /// What is on top of the video at `at`, as the export shows it: nothing
    /// while the hook plays.
    fn sync_on_top(&self, edit: &EditorState, at: f64) {
        let project = &edit.project;
        let layers = &project.timeline.layers;
        let mut cache = self.edit.pictures.borrow_mut();
        // Made once for each frame, while its picture is in Edit.
        cache.retain(|_, (pictures, _)| edit.pictures.values().any(|p| Arc::ptr_eq(p, pictures)));
        let shown = layers
            .iter()
            .filter(|layer| edit.hook_playing.is_none() && layer.shows_at(at))
            .filter_map(|layer| {
                let asset = project.asset(layer.asset)?;
                let (w, h) = asset.size?;
                let picture = match asset.kind {
                    AssetKind::Video => LAYER_FRAMES.with(|f| f.borrow().get(&layer.id).cloned()),
                    _ => edit.pictures.get(&asset.id).and_then(|pictures| {
                        let frame = pictures.at(layer.file_time(at, asset))?;
                        let index = pictures
                            .frames
                            .iter()
                            .position(|f| std::ptr::eq(f, frame))?;
                        let key = (Arc::as_ptr(pictures) as usize, index);
                        let (_, image) = cache.entry(key).or_insert_with(|| {
                            let image = Image::from_rgba8(
                                SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                                    &frame.rgba,
                                    frame.width,
                                    frame.height,
                                ),
                            );
                            (pictures.clone(), image)
                        });
                        Some(image.clone())
                    }),
                };
                Some(ui::EditOnTopView {
                    id: layer.id as i32,
                    name: asset.name.as_str().into(),
                    x: layer.x as f32,
                    y: layer.y as f32,
                    size: layer.size as f32,
                    ratio: (f64::from(h) / f64::from(w.max(1))) as f32,
                    opacity: layer.opacity as f32,
                    has_picture: picture.is_some(),
                    picture: picture.unwrap_or_default(),
                    selected: edit.selected == Selected::Layer(layer.id),
                })
            })
            .collect();
        drop(cache);
        update(&self.edit.on_top, shown);
        LAYER_FRAMES.with(|frames| {
            frames
                .borrow_mut()
                .retain(|id, _| layers.iter().any(|l| l.id == *id));
        });
    }
}

/// What the timeline and its Hook button show of the hook.
fn hook_view(edit: &EditorState) -> ui::EditHookView {
    let timeline = &edit.project.timeline;
    let (count, length) = (timeline.intro().count(), timeline.hook_length());
    let summary = match count {
        0 => String::new(),
        1 => format!("1 moment · {length:.1} s"),
        n => format!("{n} moments · {length:.1} s"),
    };
    ui::EditHookView {
        count: count as i32,
        length: length as f32,
        summary: crate::ui::i18n::tr(summary),
        long: length > HOOK_ADVISED,
    }
}

fn preview_text(edit: &EditorState) -> String {
    if let Some(error) = &edit.preview_error {
        return format!("No preview: {error}");
    }
    if !edit.project.timeline.clips.is_empty() {
        return String::new();
    }
    if !edit.importing.is_empty() {
        return "Reading video…".into();
    }
    "Add a video to start editing".into()
}

/// The thumbnails of the part of the file the clip uses, in order.
fn clip_frames<'a>(
    clip: &EditClip,
    duration: f64,
    frames: &'a [Option<Arc<VideoFrame>>],
) -> impl Iterator<Item = &'a Arc<VideoFrame>> {
    let count = frames.len();
    let (first, last) = if duration > 0.0 && count > 0 {
        let slot = |t: f64| ((t / duration * count as f64) as usize).min(count - 1);
        (slot(clip.start), slot((clip.end - 0.001).max(clip.start)))
    } else {
        (0, 0)
    };
    let within = frames.get(first..=last).unwrap_or_default();
    // Until its own pictures are taken it shows any.
    let any = within.iter().all(Option::is_none);
    let spare = frames.iter().flatten().next().filter(|_| any);
    within.iter().flatten().chain(spare)
}

fn command_action(command: EditCommand) -> EditAction {
    match command {
        EditCommand::Play => EditAction::TogglePlay,
        EditCommand::Mute => EditAction::ToggleMute,
        EditCommand::Split => EditAction::Split,
        EditCommand::Delete => EditAction::Delete,
        EditCommand::Duplicate => EditAction::Duplicate,
        EditCommand::NudgeLeft => EditAction::Nudge(false),
        EditCommand::NudgeRight => EditAction::Nudge(true),
        EditCommand::TrimStart => EditAction::TrimToPlayhead(true),
        EditCommand::TrimEnd => EditAction::TrimToPlayhead(false),
        EditCommand::StepBack => EditAction::Step(-1),
        EditCommand::StepForward => EditAction::Step(1),
        EditCommand::Rotate => EditAction::Rotate,
        EditCommand::Flip => EditAction::Flip,
        EditCommand::ResetClip => EditAction::ResetClip,
        EditCommand::AddText => EditAction::AddText,
        EditCommand::Undo => EditAction::Undo,
        EditCommand::Redo => EditAction::Redo,
        EditCommand::ClearTimeline => EditAction::ClearTimeline,
        EditCommand::ClearUnused => EditAction::ClearUnused,
        EditCommand::PlayHook => EditAction::PlayHook,
        EditCommand::FullScreen => EditAction::ToggleFullScreen,
        EditCommand::LayerCentre => EditAction::ArrangeLayer(false),
        EditCommand::LayerFill => EditAction::ArrangeLayer(true),
        EditCommand::Export => EditAction::Export,
        EditCommand::CancelExport => EditAction::CancelExport,
    }
}

/// Out-of-range indices are ignored.
fn choice_action(choice: EditChoice, index: i32) -> Option<EditAction> {
    let i = usize::try_from(index).ok()?;
    Some(match choice {
        EditChoice::Filter => EditAction::SetFilter(*Filter::ALL.get(i)?),
        EditChoice::TextColor => EditAction::SetTextColor(i),
        EditChoice::TextStyle => EditAction::SetTextStyle(*TextStyle::ALL.get(i)?),
        EditChoice::MusicFade => EditAction::SetMusicFade(i == 1),
        EditChoice::Aspect => EditAction::SetAspect(*Aspect::ALL.get(i)?),
        EditChoice::Fit => EditAction::SetFit(*Fit::ALL.get(i)?),
        EditChoice::Quality => EditAction::SetQuality(*Quality::ALL.get(i)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks_are_short() {
        assert_eq!(clock(0.0), "0:00.0");
        assert_eq!(clock(95.25), "1:35.2");
        assert_eq!(clock(3725.0), "1:02:05.0");
        assert_eq!(clock(-1.0), "0:00.0");
    }

    #[test]
    fn a_clip_shows_the_pictures_of_its_own_part() {
        let frame = |n: u8| {
            Some(Arc::new(VideoFrame {
                width: 1,
                height: 1,
                rgba: vec![n; 4],
            }))
        };
        let clip = EditClip {
            start: 5.0,
            end: 10.0,
            ..Default::default()
        };
        let shown = |frames: &[Option<Arc<VideoFrame>>]| -> Vec<u8> {
            clip_frames(&clip, 10.0, frames)
                .map(|f| f.rgba[0])
                .collect()
        };
        assert_eq!(shown(&[frame(1), frame(2), frame(3), frame(4)]), [3, 4]);
        assert_eq!(shown(&[frame(1), None, None, frame(4)]), [4]);
        assert_eq!(shown(&[frame(1), None, None, None]), [1]);
        assert!(shown(&[]).is_empty());
    }

    #[test]
    fn rows_are_kept_when_a_model_changes() {
        let model = VecModel::from(vec![1, 2, 3]);
        update(&model, vec![1, 5]);
        assert_eq!(model.iter().collect::<Vec<_>>(), [1, 5]);
        update(&model, vec![1, 5, 6, 7]);
        assert_eq!(model.iter().collect::<Vec<_>>(), [1, 5, 6, 7]);
    }
}
