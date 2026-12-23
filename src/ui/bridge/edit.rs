//! Edit: its callbacks, and what of its state the window shows.

use crate::ui::i18n::Translate;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use slint::{Color, SharedString};

use super::people::{self, People, LOOK_EVERY};
use super::studio::{crop, crop_view};
use super::*;
use crate::app::editor::{EditAction, EditParam, EditorState, Picking, Selected};
use crate::app::state::{AppMode, AppState};
use crate::domain::editor::{
    blur_spread, Aspect, AssetKind, EditClip, Entrance, Filter, Fit, Id, Layer, Quality, Sheet,
    TextStyle, HOOK_ADVISED, HOOK_ENTRANCE, LAST_MOMENT, LETTERS, TEXT_COLORS, TEXT_SIZE,
};
use crate::domain::fonts::Fonts;
use crate::domain::timing::{Grip, Timed};
use crate::domain::{Handle, StudioCrop};
use crate::services::editor::Pictures;
use crate::ui::generated as ui;
use crate::ui::soften::soften;
use ui::{EditChoice, EditCommand, EditGrip, EditKind, EditNumber, EditUi};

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
    blurs: Rc<VecModel<ui::EditTextView>>,
    blurred: Rc<VecModel<ui::EditBlurView>>,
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
            blurs: Rc::default(),
            blurred: Rc::default(),
            images: RefCell::default(),
            pictures: RefCell::default(),
            shown: Cell::new(None),
        }
    }
}

/// The preview's frames, as they come from the player.
#[derive(Default)]
struct Preview {
    /// How the frames of each size are made up; one may come late, drawn
    /// before the last change.
    sheets: Vec<Sheet>,
    /// The streamers in parts shown without their background.
    people: People,
    /// The last whole picture, while the player draws it, and how many came.
    whole: Option<VideoFrame>,
    count: u64,
    /// What was looked at last, and when.
    looked: Option<(u64, Vec<StudioCrop>)>,
    last: Option<Instant>,
    /// The last canvas, and the pictures of it blurred, by strength in
    /// hundredths: the blurs show their parts of them.
    canvas: Option<VideoFrame>,
    blurred: Vec<(u32, Image)>,
}

/// More sizes than one timeline's clips are likely to need.
const SHEETS: usize = 16;

impl Preview {
    fn expect(&mut self, sheet: Option<Sheet>) {
        let Some(sheet) = sheet.filter(|sheet| self.sheets.last() != Some(sheet)) else {
            return;
        };
        self.sheets.retain(|known| known.size != sheet.size);
        self.sheets.push(sheet);
        if self.sheets.len() > SHEETS {
            self.sheets.remove(0);
        }
    }
}

thread_local! {
    /// Only the UI thread shows frames.
    static PREVIEW: RefCell<Preview> = RefCell::default();
}

/// A part of a frame, as a frame of its own.
fn piece(frame: &VideoFrame, (x, y, width, height): (u32, u32, u32, u32)) -> VideoFrame {
    let row = frame.width as usize * 4;
    let (from, length) = (x as usize * 4, width as usize * 4);
    let lines = frame.rgba.chunks_exact(row).skip(y as usize);
    let mut rgba = Vec::with_capacity(length * height as usize);
    for line in lines.take(height as usize) {
        rgba.extend_from_slice(&line[from..from + length]);
    }
    VideoFrame {
        width,
        height,
        rgba,
    }
}

/// Shows the preview's next frame: the canvas, and the clip's whole picture
/// where the player draws it too.
pub(super) fn show_frame(window: &AppWindow, frame: VideoFrame) {
    let ui = window.global::<EditUi>();
    let sheet = PREVIEW.with_borrow(|preview| {
        let size = (frame.width, frame.height);
        preview
            .sheets
            .iter()
            .find(|sheet| sheet.size == size)
            .copied()
    });
    let shown = match sheet {
        None => {
            keep_canvas(&ui, &frame);
            frame_textures::picture(Video::Edit, frame)
        }
        Some(sheet) => {
            let apart = sheet.size != sheet.canvas;
            let whole = apart.then(|| piece(&frame, sheet.picture));
            PREVIEW.with_borrow_mut(|preview| {
                let whole = whole.as_ref().unwrap_or(&frame);
                whole_came(&ui, preview, whole);
            });
            let canvas = match apart {
                true => piece(&frame, (0, 0, sheet.canvas.0, sheet.canvas.1)),
                false => frame,
            };
            keep_canvas(&ui, &canvas);
            let canvas = frame_textures::picture(Video::Edit, canvas);
            ui.set_whole(match whole {
                Some(whole) => frame_textures::picture(Video::EditWhole, whole),
                None => canvas.clone(),
            });
            let (_, _, w, h) = sheet.picture;
            ui.set_whole_aspect(w as f32 / h.max(1) as f32);
            ui.set_has_whole(true);
            canvas
        }
    };
    ui.set_frame(shown);
    // A late frame of a timeline just emptied stays hidden.
    ui.set_has_frame(ui.get_total() > 0.0 && ui.get_preview_text().is_empty());
}

/// Keeps the canvas while there are blurs, and shows them blurring it.
fn keep_canvas(ui: &EditUi, canvas: &VideoFrame) {
    let blurs = ui.get_blurs().row_count() > 0;
    PREVIEW.with_borrow_mut(|preview| {
        preview.blurred.clear();
        preview.canvas = blurs.then(|| canvas.clone());
    });
    let rows = ui.get_blurred();
    for (at, mut row) in rows.iter().enumerate() {
        if let Some(picture) = blur_picture(f64::from(row.strength)) {
            row.picture = picture;
            row.has_picture = true;
            rows.set_row_data(at, row);
        }
    }
}

/// The last canvas blurred as strongly as `strength`, made once.
fn blur_picture(strength: f64) -> Option<Image> {
    PREVIEW.with_borrow_mut(|preview| {
        let key = (strength.clamp(0.0, 1.0) * 100.0).round() as u32;
        if let Some((_, image)) = preview.blurred.iter().find(|(k, _)| *k == key) {
            return Some(image.clone());
        }
        let canvas = preview.canvas.as_ref()?;
        let short = f64::from(canvas.width.min(canvas.height));
        let image = frame_textures::plain(&soften(canvas, blur_spread(strength, short)));
        preview.blurred.push((key, image.clone()));
        Some(image)
    })
}

/// The clip's next whole picture: the streamers move with it.
fn whole_came(ui: &EditUi, preview: &mut Preview, whole: &VideoFrame) {
    preview.count += 1;
    // Kept also while nobody is cut out: a video that stands still sends no
    // other picture once someone is.
    preview.whole = Some(whole.clone());
    let on_top = ui.get_on_top();
    if !on_top.iter().any(|item| item.cut_out) {
        return;
    }
    preview.people.came(whole, |crop, person| {
        let crop = crop_view(crop);
        for (at, mut item) in on_top.iter().enumerate() {
            if item.cut_out && item.crop == crop {
                item.picture = person.clone();
                item.has_picture = true;
                on_top.set_row_data(at, item);
            }
        }
    });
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
                let image = frame_textures::plain(&frame);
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

fn place_view(id: Id, (x, y): (f64, f64), (width, height): (f64, f64)) -> ui::EditPlaceView {
    ui::EditPlaceView {
        id: id as i32,
        x: x as f32,
        y: y as f32,
        width: width as f32,
        height: height as f32,
    }
}

/// `75`, `1:15` or `1:15.5` → 75.5 seconds; `None` for anything else.
pub(super) fn parse_time(text: &str) -> Option<f64> {
    let text = text.trim().trim_end_matches('s').trim().replace(',', ".");
    if text.is_empty() {
        return None;
    }
    let mut seconds = 0.0;
    for (i, part) in text.rsplit(':').enumerate() {
        let value: f64 = part.trim().parse().ok()?;
        if !value.is_finite() || value < 0.0 || i > 2 || (i > 0 && part.contains('.')) {
            return None;
        }
        seconds += value * 60f64.powi(i as i32);
    }
    Some(seconds)
}

/// `25`, `12.5 %` or `12,5` → a share of 1; `None` for anything else.
fn parse_percent(text: &str) -> Option<f64> {
    let text = text.trim().trim_end_matches('%').trim().replace(',', ".");
    let value: f64 = text.parse().ok()?;
    (value.is_finite() && value >= 0.0).then_some(value / 100.0)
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

/// `95.25` → `1:35.25`
fn fine_clock(seconds: f64) -> String {
    let hundredths = (seconds.max(0.0) * 100.0 + 1e-6).floor() as u64;
    let whole = clock((hundredths / 10) as f64 / 10.0);
    format!("{whole}{}", hundredths % 10)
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

/// What a clip's effects are, for their block on the timeline: "Warm · 1.5×".
/// Empty for a clip without any.
fn clip_effects(clip: &EditClip) -> String {
    let mut all: Vec<SharedString> = Vec::new();
    match clip.filter {
        Filter::None => {}
        Filter::Vivid => all.push("Vivid".tr()),
        Filter::Warm => all.push("Warm".tr()),
        Filter::Cool => all.push("Cool".tr()),
        Filter::BlackWhite => all.push("B&W".tr()),
        Filter::Vintage => all.push("Vintage".tr()),
    }
    if [clip.brightness, clip.contrast, clip.saturation] != [0.0; 3] {
        all.push("Colour".tr());
    }
    if clip.speed != 1.0 {
        all.push(format!("{}×", (clip.speed * 100.0).round() / 100.0).into());
    }
    if clip.volume == 0.0 {
        all.push("Mute".tr());
    } else if clip.volume != 1.0 {
        all.push("Volume".tr());
    }
    if clip.fade_in != 0.0 {
        all.push("Fade in".tr());
    }
    if clip.fade_out != 0.0 {
        all.push("Fade out".tr());
    }
    if clip.rotation != 0 {
        all.push(format!("{}°", i32::from(clip.rotation % 4) * 90).into());
    }
    if clip.flip {
        all.push("Mirror".tr());
    }
    all.join(" · ")
}

/// What Edit's open dialog is for.
#[derive(Debug, Clone, Copy)]
enum Picked {
    Media,
    Music,
    Layers,
    Open,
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
        ui.set_blurs(ModelRc::from(self.edit.blurs.clone()));
        ui.set_blurred(ModelRc::from(self.edit.blurred.clone()));
        let colors: Vec<Color> = TEXT_COLORS.iter().map(|c| rgb(*c)).collect();
        ui.set_text_colors(ModelRc::new(VecModel::from(colors)));
        ui.on_parse_time(|text| parse_time(&text).map_or(-1.0, |s| s as f32));
        ui.on_parse_percent(|text| parse_percent(&text).map_or(-1.0, |v| v as f32));
        ui.on_clock(|seconds| {
            let text = clock(f64::from(seconds));
            // Ruler labels: tenths only where they differ.
            SharedString::from(text.strip_suffix(".0").unwrap_or(&text))
        });

        let bridge = self.clone();
        self.connect_project(window);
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
                EditNumber::MusicVolume => EditParam::MusicVolume,
                EditNumber::LayerVolume => EditParam::LayerVolume,
                EditNumber::LayerOpacity => EditParam::LayerOpacity,
                EditNumber::BlurStrength => EditParam::BlurStrength,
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
        ui.on_open_files(move || bridge.show_edit_dialog(Picked::Open));
        let bridge = self.clone();
        ui.on_cut_part(move |view| bridge.edit_action(EditAction::CutPart(crop(&view))));
        let bridge = self.clone();
        ui.on_set_cut_out(move |on| bridge.edit_action(EditAction::SetCutOut(on)));
        let bridge = self.clone();
        ui.on_set_see_through(move |on| bridge.edit_action(EditAction::SetSeeThrough(on)));
        ui.on_part_hit(|view, x, y, reach_x, reach_y| {
            match crop(&view).hit((x, y), (reach_x, reach_y)) {
                None => -1,
                Some(Handle::Move) => 0,
                Some(corner) => 1 + index_of(&Handle::CORNERS, corner),
            }
        });
        ui.on_part_drag(|view, handle, dx, dy| {
            let corner = usize::try_from(handle - 1).ok();
            let handle = corner.and_then(|i| Handle::CORNERS.get(i).copied());
            crop_view(crop(&view).dragged(handle.unwrap_or(Handle::Move), (dx, dy)))
        });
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
        ui.on_grab(move |kind, id, grip, at| {
            let id = id as Id;
            let item = match kind {
                EditKind::Text => Timed::Text(id),
                EditKind::Blur => Timed::Blur(id),
                EditKind::Layer => Timed::Layer(id),
                EditKind::Moment => Timed::Moment(id),
                EditKind::None | EditKind::Clip | EditKind::Music | EditKind::Effects => return,
            };
            let grip = match grip {
                EditGrip::Body => Grip::Body,
                EditGrip::Start => Grip::Start,
                EditGrip::End => Grip::End,
            };
            bridge.edit_action(EditAction::Grab(item, grip, f64::from(at)));
        });
        let bridge = self.clone();
        ui.on_drag_to(move |at, pixel, snap| {
            let (at, pixel) = (f64::from(at), f64::from(pixel));
            bridge.edit_action(EditAction::DragTo { at, pixel, snap });
        });
        let bridge = self.clone();
        ui.on_drop(move || bridge.edit_action(EditAction::Drop));
        let bridge = self.clone();
        ui.on_cancel_drag(move || bridge.edit_action(EditAction::CancelDrag));
        let bridge = self.clone();
        ui.on_snapped(move |at, from, pixel, snap| {
            let [at, from, pixel] = [at, from, pixel].map(f64::from);
            let controller = bridge.controller.borrow();
            controller.snapped(at, from, pixel, snap) as f32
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
                EditKind::Blur => Selected::Blur(id as Id),
                EditKind::Effects => Selected::Effects(id as Id),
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
        ui.on_add_to_hook(move |from, to| {
            bridge.edit_action(EditAction::AddToHook(f64::from(from), f64::from(to)))
        });
        let bridge = self.clone();
        ui.on_size_text(move |id, x, y, size| {
            bridge.edit_action(EditAction::SizeText(
                id as Id,
                f64::from(x),
                f64::from(y),
                f64::from(size),
            ))
        });
        let bridge = self.clone();
        ui.on_start_typing(move |id| bridge.edit_action(EditAction::StartTyping(id as Id)));
        let bridge = self.clone();
        ui.on_stop_typing(move || bridge.edit_action(EditAction::StopTyping));
        let bridge = self.clone();
        ui.on_type_text(move |id, text| {
            bridge.edit_action(EditAction::TypeText(id as Id, text.to_string()))
        });
        let bridge = self.clone();
        ui.on_place_blur(move |id, x, y, width, height| {
            let [x, y, width, height] = [x, y, width, height].map(f64::from);
            bridge.edit_action(EditAction::PlaceBlur(id as Id, x, y, width, height))
        });
        let bridge = self.clone();
        ui.on_paste_at(move |x, y| {
            bridge.edit_action(EditAction::Paste(Some((f64::from(x), f64::from(y)))))
        });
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
                    Picked::Music => {
                        let picked = dialogs::pick_music(window.window()).await;
                        picked.into_iter().collect()
                    }
                    Picked::Media => dialogs::pick_videos(window.window()).await,
                    Picked::Open => dialogs::open_videos(window.window()).await,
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
                Picked::Open => EditAction::OpenFiles(picked),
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
        } else if state.edit.drag.is_some() {
            // Only what is dragged moved.
            let known = self.edit.images.borrow();
            self.sync_items(&ui, &state.edit, &mut |frame| {
                let key = Arc::as_ptr(frame) as usize;
                let image = known.get(&key).map(|(_, image)| image.clone());
                image.unwrap_or_else(|| frame_textures::plain(frame))
            });
        }
        if changed || position {
            PREVIEW.with_borrow_mut(|preview| {
                preview.expect(state.edit.sheet);
                if state.edit.sheet.is_none() {
                    preview.whole = None;
                }
                preview.people.take(&state.cutout);
            });
            self.sync_edit_position(&ui, state);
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
            let image = old.unwrap_or_else(|| frame_textures::plain(frame));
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
                    length: match asset.kind {
                        AssetKind::Image => "Picture".to_owned(),
                        _ => length,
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
                    speed: clip.speed as f32,
                    muted: clip.volume <= 0.0,
                    filter: index_of(&Filter::ALL, clip.filter),
                    flipped: clip.flip,
                    effects: clip_effects(clip).into(),
                    effects_selected: edit.selected == Selected::Effects(clip.id),
                    selected: edit.selected == Selected::Clip(clip.id),
                    missing: edit.missing.contains(&clip.asset),
                }
            })
            .collect();
        update(&self.edit.clips, clips);
        ui.set_has_effects(timeline.clips.iter().any(EditClip::has_effects));
        ui.set_hook_shown(edit.hook_shown());

        self.sync_items(ui, edit, &mut image);
        *self.edit.images.borrow_mut() = images;

        ui.set_typing(edit.typing.map_or(0, |id| id as i32));
        ui.set_can_paste(edit.copied.is_some() && !timeline.clips.is_empty());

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
        let mut geometry = ui::EditPlaceView::default();
        match edit.selected {
            Selected::Clip(id) | Selected::Effects(id) => {
                let at = timeline.clips.iter().position(|c| c.id == id);
                if let (Some(clip), Some(i)) = (project.clip(id), at) {
                    kind = match edit.selected {
                        Selected::Effects(_) => EditKind::Effects,
                        _ => EditKind::Clip,
                    };
                    ui.set_clip(ui::EditClipProps {
                        id: clip.id as i32,
                        name: project
                            .asset(clip.asset)
                            .map_or("", |a| a.name.as_str())
                            .into(),
                        start: timeline.starts().get(i).copied().unwrap_or(0.0) as f32,
                        length: clip.length() as f32,
                        rotation: i32::from(clip.rotation % 4),
                        flipped: clip.flip,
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
                    geometry = place_view(id, (text.x, text.y), (text.size, 0.0));
                    ui.set_text(ui::EditTextProps {
                        id: id as i32,
                        text: text.text.as_str().into(),
                        size: text.size as f32,
                        smallest: TEXT_SIZE.0 as f32,
                        largest: TEXT_SIZE.1 as f32,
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
                    geometry = place_view(id, (layer.x, layer.y), (layer.size, 0.0));
                    let asset = project.asset(layer.asset);
                    ui.set_layer(ui::EditLayerProps {
                        name: layer_name(layer, asset),
                        sound: layer.part.is_none()
                            && asset.is_some_and(|a| a.has_audio && !a.is_picture()),
                        part: layer.part.is_some(),
                        crop: layer.part.map(|p| crop_view(p.crop)).unwrap_or_default(),
                        cut_out: layer.part.is_some_and(|p| p.cut_out),
                        see_through: layer.part.is_some_and(|p| p.see_through),
                        size: layer.size as f32,
                        volume: layer.volume as f32,
                        opacity: layer.opacity as f32,
                    });
                }
            }
            Selected::Blur(id) => {
                if let Some(blur) = project.blur(id) {
                    kind = EditKind::Blur;
                    geometry = place_view(id, (blur.x, blur.y), (blur.width, blur.height));
                    ui.set_blur_strength(blur.strength as f32);
                }
            }
            Selected::Music if timeline.music.is_some() => kind = EditKind::Music,
            Selected::Moment(id) if timeline.hook.iter().any(|m| m.id == id) => {
                kind = EditKind::Moment
            }
            _ => {}
        }
        ui.set_kind(kind);
        ui.set_geometry(geometry);
        ui.set_picking(edit.picking.is_some());
        ui.set_picking_again(matches!(edit.picking, Some(Picking::Change(_))));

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
        if edit.sheet.is_none() {
            ui.set_has_whole(false);
        }
        ui.set_preview_text(crate::ui::i18n::tr(preview_text(edit)));
        // The first clip whose file isn't there, to look for it.
        let mut used = timeline.clips.iter().map(|c| c.asset);
        let missing = used.find(|id| edit.missing.contains(id));
        ui.set_missing(missing.map_or(0, |id| id as i32));
    }

    /// What has a time of its own, on its tracks, and what of it is selected
    /// and dragged.
    fn sync_items(
        &self,
        ui: &EditUi,
        edit: &EditorState,
        image: &mut dyn FnMut(&Arc<VideoFrame>) -> Image,
    ) {
        let project = &edit.project;
        let timeline = &project.timeline;
        // While something is dragged every block keeps its row.
        let laid_out = edit.laid_out();
        let count = |rows: &[usize]| rows.iter().max().map_or(0, |last| *last as i32 + 1);
        let mut chosen = ui::EditChosenView::default();
        let mut choose = |kind, id: Id, index: usize, (start, end): (f64, f64), row: usize| {
            chosen = ui::EditChosenView {
                kind,
                id: id as i32,
                index: index as i32,
                start: start as f32,
                end: end as f32,
                row: row as i32,
            };
        };

        // The intro's moments packed from the start, in their order; those
        // only picked under their parts.
        let rows = laid_out.moment_rows();
        ui.set_hook_rows(count(&rows));
        let row_of = |id: Id| {
            let place = laid_out.hook.iter().position(|m| m.id == id);
            place.and_then(|i| rows.get(i).copied()).unwrap_or(0)
        };
        let held = edit
            .drag
            .as_ref()
            .and_then(|drag| match (drag.item, drag.pulled) {
                (Timed::Moment(id), Some(pulled)) => Some((id, drag.grip, pulled.block)),
                _ => None,
            });
        let mut intro = 0.0;
        let mut number = 0;
        let moments: Vec<ui::EditMomentView> = timeline
            .hook
            .iter()
            .filter_map(|moment| Some((moment, timeline.moment_span(moment)?)))
            .enumerate()
            .map(|(index, (moment, (from, to)))| {
                let held = held.filter(|(id, ..)| *id == moment.id);
                let mut start = from;
                if moment.placed {
                    number += 1;
                    start = intro;
                    // Those after it wait for the end of a drag at its start.
                    intro += match held {
                        Some((_, Grip::Start, block)) => block.1 - intro,
                        _ => to - from,
                    };
                }
                let block = held.map_or((start, start + to - from), |(.., block)| block);
                let selected = edit.selected == Selected::Moment(moment.id);
                if selected {
                    let row = row_of(moment.id);
                    choose(EditKind::Moment, moment.id, index, block, row);
                }
                ui::EditMomentView {
                    id: moment.id as i32,
                    number: if moment.placed { number } else { 0 },
                    start: block.0 as f32,
                    from: from as f32,
                    length: (to - from) as f32,
                    placed: moment.placed,
                    row: row_of(moment.id) as i32,
                    selected,
                }
            })
            .collect();
        update(&self.edit.moments, moments);
        ui.set_hook(hook_view(edit));

        let rows = laid_out.layer_rows();
        ui.set_layer_rows(count(&rows));
        let mut layers = Vec::with_capacity(rows.len());
        for (index, (layer, row)) in timeline.layers.iter().zip(rows).enumerate() {
            let selected = edit.selected == Selected::Layer(layer.id);
            if selected {
                let span = (layer.start, layer.end);
                choose(EditKind::Layer, layer.id, index, span, row);
            }
            let frame = edit
                .thumbs
                .get(&layer.asset)
                .and_then(|all| all.iter().flatten().next());
            layers.push(ui::EditLayerView {
                id: layer.id as i32,
                name: layer_name(layer, project.asset(layer.asset)),
                start: layer.start as f32,
                end: layer.end as f32,
                row: row as i32,
                has_picture: frame.is_some(),
                picture: frame.map(&mut *image).unwrap_or_default(),
                selected,
                missing: edit.missing.contains(&layer.asset),
            });
        }
        update(&self.edit.layers, layers);

        let rows = laid_out.text_rows();
        ui.set_text_rows(count(&rows));
        let mut texts = Vec::with_capacity(rows.len());
        for (index, (text, row)) in timeline.texts.iter().zip(rows).enumerate() {
            let selected = edit.selected == Selected::Text(text.id);
            if selected {
                let span = (text.start, text.end);
                choose(EditKind::Text, text.id, index, span, row);
            }
            texts.push(ui::EditTextView {
                id: text.id as i32,
                // On one line, as its block is.
                text: text.text.replace('\n', " ").into(),
                start: text.start as f32,
                end: text.end as f32,
                row: row as i32,
                selected,
            });
        }
        update(&self.edit.texts, texts);

        let rows = laid_out.blur_rows();
        ui.set_blur_rows(count(&rows));
        let mut blurs = Vec::with_capacity(rows.len());
        for (index, (blur, row)) in timeline.blurs.iter().zip(rows).enumerate() {
            let selected = edit.selected == Selected::Blur(blur.id);
            if selected {
                let span = (blur.start, blur.end);
                choose(EditKind::Blur, blur.id, index, span, row);
            }
            blurs.push(ui::EditTextView {
                id: blur.id as i32,
                text: SharedString::new(),
                start: blur.start as f32,
                end: blur.end as f32,
                row: row as i32,
                selected,
            });
        }
        update(&self.edit.blurs, blurs);

        ui.set_chosen(chosen);
        ui.set_drag(drag_view(edit));
    }

    /// Texts are shown in `fonts`, as they are exported.
    fn sync_edit_position(&self, ui: &EditUi, state: &AppState) {
        let (edit, fonts): (&EditorState, Fonts) = (&state.edit, state.settings.edit.fonts);
        let timeline = &edit.project.timeline;
        let t = edit.position;
        // Stopped, fine enough to tell one frame from the next.
        let now = |t: f64| match edit.playing {
            true => clock(t),
            false => fine_clock(t),
        };
        ui.set_time_text(format!("{} / {}", now(t), clock(timeline.length())).into());
        // The playhead stays while the preview shows what is dragged.
        ui.set_position(edit.playhead() as f32);
        ui.set_position_text(now(edit.playhead()).into());
        // The hook's moments don't fade, and the texts come after it.
        let hook = edit.hook_playing.is_some();
        let shade = timeline
            .locate(t)
            .filter(|_| !hook)
            .map_or(0.0, |(index, at)| {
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
        let at = t.min(timeline.length() - LAST_MOMENT);
        let overlays = timeline
            .texts
            .iter()
            .filter(|text| !hook && text.start <= at && at < text.end)
            .map(|text| {
                let face = fonts.face_for(&text.text);
                ui::EditOverlayView {
                    id: text.id as i32,
                    text: text.text.as_str().into(),
                    x: text.x as f32,
                    y: text.y as f32,
                    letters: (text.size * LETTERS) as f32,
                    size: text.size as f32,
                    smallest: TEXT_SIZE.0 as f32,
                    largest: TEXT_SIZE.1 as f32,
                    family: face.family.into(),
                    em: (1.0 / face.letter) as f32,
                    line: face.line as f32,
                    color: rgb(text.rgb()),
                    back: rgb(text.back()),
                    style: index_of(&TextStyle::ALL, text.style),
                    start: text.start as f32,
                    end: text.end as f32,
                    selected: edit.selected == Selected::Text(text.id),
                }
            })
            .collect();
        update(&self.edit.overlays, overlays);
        // Under what is on top, so not while the hook plays either.
        let blurred = timeline
            .blurs
            .iter()
            // Without a picture there is nothing to blur.
            .filter(|blur| !hook && edit.preview_error.is_none() && blur.shows_at(at))
            .map(|blur| {
                let picture = blur_picture(blur.strength);
                ui::EditBlurView {
                    id: blur.id as i32,
                    x: blur.x as f32,
                    y: blur.y as f32,
                    width: blur.width as f32,
                    height: blur.height as f32,
                    strength: blur.strength as f32,
                    start: blur.start as f32,
                    end: blur.end as f32,
                    has_picture: picture.is_some(),
                    picture: picture.unwrap_or_default(),
                    selected: edit.selected == Selected::Blur(blur.id),
                }
            })
            .collect();
        update(&self.edit.blurred, blurred);
        self.sync_on_top(edit, at);
        ui.set_exporting(edit.export.is_some());
        ui.set_progress(edit.export.unwrap_or(0.0));
        ui.set_part_note(crate::ui::i18n::tr(part_note(state, at)));
        ui.set_status(crate::ui::i18n::tr(edit.status.as_str()));
        let output = edit.saved_output().map(|path| path.display().to_string());
        ui.set_saved_path(output.unwrap_or_default().into());
    }
}

impl Bridge {
    /// Has the streamers in parts shown without their background looked for,
    /// when it is time to: in a video that stands still once, in one that
    /// plays again and again.
    pub(super) fn look_in_edit(&self) {
        let crops = {
            let controller = self.controller.borrow();
            let edit = controller.state().mode == AppMode::Edit;
            match edit && controller.can_look_at_people() {
                true => controller.people_in(),
                false => return,
            }
        };
        let picture = PREVIEW.with_borrow_mut(|preview| {
            let newest = preview.people.newest.take();
            let now = Some((preview.count, crops));
            let waits = preview.last.is_some_and(|at| at.elapsed() < LOOK_EVERY);
            if newest.is_none() && (waits || preview.looked == now) {
                return None;
            }
            let picture = match newest {
                Some(picture) => picture,
                None => people::picture(preview.whole.as_ref()?),
            };
            preview.looked = now;
            preview.last = Some(Instant::now());
            Some(picture)
        });
        if let Some(picture) = picture {
            self.dispatch(Action::LookAtPeople(picture));
        }
    }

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
            .filter(|layer| edit.hook_playing.is_none() && project.shows(layer, at))
            .filter_map(|layer| {
                let asset = project.asset(layer.asset)?;
                let (w, h) = project.layer_size(layer)?;
                let part = layer.part;
                let picture = match asset.kind {
                    // Until someone is found its background stays.
                    AssetKind::Video if part.is_some() => part
                        .filter(|part| part.cut_out)
                        .and_then(|part| PREVIEW.with_borrow(|p| p.people.within(part.crop))),
                    AssetKind::Video => LAYER_FRAMES.with(|f| f.borrow().get(&layer.id).cloned()),
                    _ => edit.pictures.get(&asset.id).and_then(|pictures| {
                        let frame = pictures.at(layer.file_time(at, asset))?;
                        let index = pictures
                            .frames
                            .iter()
                            .position(|f| std::ptr::eq(f, frame))?;
                        let key = (Arc::as_ptr(pictures) as usize, index);
                        let (_, image) = cache.entry(key).or_insert_with(|| {
                            let image = frame_textures::plain(frame);
                            (pictures.clone(), image)
                        });
                        Some(image.clone())
                    }),
                };
                Some(ui::EditOnTopView {
                    id: layer.id as i32,
                    name: layer_name(layer, Some(asset)),
                    x: layer.x as f32,
                    y: layer.y as f32,
                    size: layer.size as f32,
                    ratio: (f64::from(h) / f64::from(w.max(1))) as f32,
                    opacity: layer.opacity as f32,
                    start: layer.start as f32,
                    end: layer.end as f32,
                    has_picture: picture.is_some(),
                    picture: picture.unwrap_or_default(),
                    selected: edit.selected == Selected::Layer(layer.id),
                    part: part.is_some(),
                    crop: part.map(|p| crop_view(p.crop)).unwrap_or_default(),
                    cut_out: part.is_some_and(|p| p.cut_out),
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

fn layer_name(layer: &Layer, asset: Option<&crate::domain::editor::Asset>) -> SharedString {
    let name = asset.map_or("", |a| a.name.as_str());
    match layer.part {
        Some(_) => crate::ui::i18n::tr(format!("Part of {name}")),
        None => name.into(),
    }
}

/// What to know about the selected part shown without its background.
fn part_note(state: &AppState, at: f64) -> String {
    let project = &state.edit.project;
    let Selected::Layer(id) = state.edit.selected else {
        return String::new();
    };
    let Some(layer) = project.layer(id) else {
        return String::new();
    };
    let Some(part) = layer.part.filter(|part| part.cut_out) else {
        return String::new();
    };
    if let Some(setup) = &state.cutout.setup {
        return setup.clone();
    }
    let mut stills = state.cutout.stills.iter();
    let nobody = stills.any(|still| still.crop == part.crop && still.person.is_none());
    match nobody && project.shows(layer, at) {
        true => "Nobody is seen in this part now. Draw its box round the whole person".into(),
        false => String::new(),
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

/// When what is dragged shows now, and what it snapped to.
fn drag_view(edit: &EditorState) -> ui::EditDragView {
    let Some(drag) = &edit.drag else {
        return ui::EditDragView {
            guide: -1.0,
            ..Default::default()
        };
    };
    let (start, end) = edit.project.span(drag.item).unwrap_or_default();
    ui::EditDragView {
        active: true,
        grip: match drag.grip {
            Grip::Body => EditGrip::Body,
            Grip::Start => EditGrip::Start,
            Grip::End => EditGrip::End,
        },
        guide: drag.pulled.and_then(|p| p.guide).unwrap_or(-1.0) as f32,
        times: format!("{} – {}", fine_clock(start), fine_clock(end)).into(),
        length: format!("{:.2} s", end - start).tr(),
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
        EditCommand::Hook => EditAction::Hook,
        EditCommand::DeleteHook => EditAction::DeleteHook,
        EditCommand::FullScreen => EditAction::ToggleFullScreen,
        EditCommand::LayerCentre => EditAction::ArrangeLayer(false),
        EditCommand::LayerFill => EditAction::ArrangeLayer(true),
        EditCommand::PickPart => EditAction::PickPart(false),
        EditCommand::PickAgain => EditAction::PickPart(true),
        EditCommand::StopPicking => EditAction::StopPicking,
        EditCommand::SavePart => EditAction::SavePart,
        EditCommand::AddBlur => EditAction::AddBlur,
        EditCommand::Copy => EditAction::Copy,
        EditCommand::Paste => EditAction::Paste(None),
        EditCommand::Cut => EditAction::Cut,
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
        EditChoice::Rotation if i < 4 => EditAction::SetRotation(i as u8),
        EditChoice::Rotation => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_times_are_read() {
        assert_eq!(parse_time("75"), Some(75.0));
        assert_eq!(parse_time("1:15.5"), Some(75.5));
        assert_eq!(parse_time(" 2.5 s"), Some(2.5));
        assert_eq!(parse_time("1:00:01"), Some(3601.0));
        assert_eq!(parse_time("0:02,5"), Some(2.5));
        for wrong in ["", "abc", "-1", "1.5:00", "1:2:3:4", "inf"] {
            assert_eq!(parse_time(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn typed_percentages_are_read() {
        for (typed, share) in [
            ("25", 0.25),
            (" 12.5 % ", 0.125),
            ("12,5", 0.125),
            ("0", 0.0),
        ] {
            assert_eq!(parse_percent(typed), Some(share), "{typed}");
        }
        for wrong in ["", "%", "abc", "-5", "nan", "inf", "1:20"] {
            assert_eq!(parse_percent(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn clocks_are_short() {
        assert_eq!(clock(0.0), "0:00.0");
        assert_eq!(clock(95.25), "1:35.2");
        assert_eq!(clock(3725.0), "1:02:05.0");
        assert_eq!(clock(-1.0), "0:00.0");
        // Each frame of 30 a second has its own.
        assert_eq!(fine_clock(95.25), "1:35.25");
        assert_eq!(fine_clock(1.0 + 1.0 / 30.0), "0:01.03");
        assert_eq!(fine_clock(1.0 + 2.0 / 30.0), "0:01.06");
        assert_eq!(fine_clock(3725.0), "1:02:05.00");
    }

    #[test]
    fn a_frame_is_taken_apart_by_its_place_on_the_sheet() {
        let frame = VideoFrame {
            width: 3,
            height: 2,
            rgba: (0..6u8).flat_map(|n| [n; 4]).collect(),
        };
        let part = piece(&frame, (1, 0, 2, 2));
        assert_eq!((part.width, part.height), (2, 2));
        let shown: Vec<u8> = part.rgba.iter().step_by(4).copied().collect();
        assert_eq!(shown, [1, 2, 4, 5]);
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
