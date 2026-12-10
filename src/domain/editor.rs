//! Edit: a small video editor. The timeline (clips in sequence, videos and
//! pictures on top of them, texts over them, music under them), what can be
//! done to it, and how one clip looks.
//! Pure data and arithmetic; times are seconds.

use std::path::{Path, PathBuf};

use super::captions::{clean, stamp};
use super::fonts::Fonts;
use super::media::Rational;

/// Nothing on the timeline is shorter than this.
pub const MIN_LENGTH: f64 = 0.1;
pub const SPEED: (f64, f64) = (0.25, 4.0);
pub const MAX_VOLUME: f64 = 2.0;
pub const MAX_FADE: f64 = 3.0;
const TEXT_LENGTH: f64 = 3.0;
const MAX_TEXT_CHARS: usize = 120;
/// How long the white flash that opens each of the hook's moments, and the
/// video after them, lasts.
pub const HOOK_ENTRANCE: f64 = 0.25;
/// Viewers decide in the first seconds: a hook longer than this loses them.
pub const HOOK_ADVISED: f64 = 10.0;

pub type Id = u32;

/// What a file is to Edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AssetKind {
    /// A video, or sound only.
    #[default]
    Video,
    /// A still picture: it has no time of its own.
    Image,
    /// A moving picture that repeats, as GIFs do.
    Gif,
}

/// A file that can be put on the timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct Asset {
    pub id: Id,
    pub path: PathBuf,
    pub name: String,
    /// Seconds; 0 for a still picture.
    pub duration: f64,
    pub kind: AssetKind,
    /// As shown, after rotation and pixel shape. `None` without a picture.
    pub size: Option<(u32, u32)>,
    pub frame_rate: Option<Rational>,
    pub has_audio: bool,
    /// Edit's own link to the file while it is on the timeline, so that
    /// deleting the original doesn't break the edit.
    pub kept: Option<PathBuf>,
}

impl Asset {
    /// The file to read.
    pub fn file(&self) -> &Path {
        self.kept.as_deref().unwrap_or(&self.path)
    }

    pub fn has_video(&self) -> bool {
        self.size.is_some()
    }

    /// A picture, still or moving: it goes only on top of the video.
    pub fn is_picture(&self) -> bool {
        self.kind != AssetKind::Video
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    None,
    Vivid,
    Warm,
    Cool,
    BlackWhite,
    Vintage,
}

impl Filter {
    pub const ALL: [Self; 6] = [
        Self::None,
        Self::Vivid,
        Self::Warm,
        Self::Cool,
        Self::BlackWhite,
        Self::Vintage,
    ];

    fn graph(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Vivid => Some("eq=contrast=1.08:saturation=1.4"),
            Self::Warm => Some("colorbalance=rs=0.06:rm=0.09:bs=-0.06:bm=-0.09"),
            Self::Cool => Some("colorbalance=rs=-0.06:rm=-0.09:bs=0.06:bm=0.09"),
            Self::BlackWhite => Some("hue=s=0"),
            Self::Vintage => Some("curves=preset=vintage"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EditClip {
    pub id: Id,
    pub asset: Id,
    /// The part of the file used, in the file's own time.
    pub start: f64,
    pub end: f64,
    pub speed: f64,
    /// `0..=2`; 1 is unchanged.
    pub volume: f64,
    pub filter: Filter,
    /// `-1..=1`; 0 is unchanged.
    pub brightness: f64,
    pub contrast: f64,
    pub saturation: f64,
    /// Quarter turns clockwise.
    pub rotation: u8,
    pub flip: bool,
    pub fade_in: f64,
    pub fade_out: f64,
}

impl Default for EditClip {
    fn default() -> Self {
        Self {
            id: 0,
            asset: 0,
            start: 0.0,
            end: 0.0,
            speed: 1.0,
            volume: 1.0,
            filter: Filter::None,
            brightness: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            rotation: 0,
            flip: false,
            fade_in: 0.0,
            fade_out: 0.0,
        }
    }
}

impl EditClip {
    /// How long it plays.
    pub fn length(&self) -> f64 {
        (self.end - self.start).max(0.0) / self.speed
    }

    /// Fades never overlap.
    pub fn fades(&self) -> (f64, f64) {
        let length = self.length();
        let sum = self.fade_in + self.fade_out;
        let scale = if sum > length { length / sum } else { 1.0 };
        (self.fade_in * scale, self.fade_out * scale)
    }

    /// How visible and audible the clip is `at` seconds after it starts.
    pub fn fade_level(&self, at: f64) -> f64 {
        let (fade_in, fade_out) = self.fades();
        let up = if fade_in > 0.0 { at / fade_in } else { 1.0 };
        let left = self.length() - at;
        let down = if fade_out > 0.0 { left / fade_out } else { 1.0 };
        up.min(down).clamp(0.0, 1.0)
    }

    /// Removes every effect; the cut stays.
    pub fn reset(&mut self) {
        *self = Self {
            id: self.id,
            asset: self.asset,
            start: self.start,
            end: self.end,
            ..Self::default()
        };
    }

    /// Filters that place the clip's picture on a `canvas`, colours included.
    /// The first filter's input and the last one's output are left open;
    /// `tag` keeps inner labels apart when several are joined in one graph.
    pub fn picture(&self, (w, h): (u32, u32), fit: Fit, tag: &str) -> String {
        let mut graph = String::from("scale=trunc(iw*sar/2)*2:trunc(ih/2)*2,setsar=1");
        match self.rotation % 4 {
            1 => graph.push_str(",transpose=clock"),
            2 => graph.push_str(",hflip,vflip"),
            3 => graph.push_str(",transpose=cclock"),
            _ => {}
        }
        if self.flip {
            graph.push_str(",hflip");
        }
        match fit {
            Fit::Bars => graph.push_str(&format!(
                ",scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2,\
                 pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:black"
            )),
            Fit::Fill => graph.push_str(&format!(
                ",scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}"
            )),
            Fit::Blur => {
                let (sw, sh) = ((w / 4) & !1, (h / 4) & !1);
                // boxblur blurs each plane by itself. Frames decoded on the
                // graphics card come as NV12, whose two colour planes are
                // one, and came out half grey, half green: yuv420p first.
                graph.push_str(&format!(
                    ",split=2[bs{tag}][fs{tag}];\
                     [bs{tag}]scale={sw}:{sh}:force_original_aspect_ratio=increase,\
                     crop={sw}:{sh},format=yuv420p,boxblur=8:2,scale={w}:{h},setsar=1[bg{tag}];\
                     [fs{tag}]scale={w}:{h}:force_original_aspect_ratio=decrease:\
                     force_divisible_by=2,setsar=1[fg{tag}];\
                     [bg{tag}][fg{tag}]overlay=(W-w)/2:(H-h)/2"
                ));
            }
        }
        if let Some(filter) = self.filter.graph() {
            graph.push(',');
            graph.push_str(filter);
        }
        if self.brightness != 0.0 || self.contrast != 0.0 || self.saturation != 0.0 {
            graph.push_str(&format!(
                ",eq=brightness={:.3}:contrast={:.3}:saturation={:.3}",
                self.brightness * 0.4,
                1.0 + self.contrast * if self.contrast < 0.0 { 0.8 } else { 1.0 },
                1.0 + self.saturation * if self.saturation < 0.0 { 1.0 } else { 1.5 },
            ));
        }
        graph.push_str(",format=yuv420p,setsar=1");
        graph
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextStyle {
    #[default]
    Outline,
    Box,
    Plain,
}

impl TextStyle {
    pub const ALL: [Self; 3] = [Self::Outline, Self::Box, Self::Plain];
}

/// `0xRRGGBB`, offered as swatches.
/// The colours offered for texts: white, black, then the colours of reels.
pub const TEXT_COLORS: [u32; 10] = [
    0xFFFFFF, 0x111111, 0xFFE52C, 0xFF9F1C, 0xFF4D4D, 0xFF5FCB, 0xA66CFF, 0x5AA9FF, 0x2EE6D6,
    0x3DDC84,
];

#[derive(Debug, Clone, PartialEq)]
pub struct TextItem {
    pub id: Id,
    pub text: String,
    /// Timeline seconds.
    pub start: f64,
    pub end: f64,
    /// Centre of the text, as a fraction of the picture.
    pub x: f64,
    pub y: f64,
    /// Its size as a fraction of the picture's shorter side. Its letters
    /// stand [`LETTERS`] of it tall, whatever the font.
    pub size: f64,
    /// `0xRRGGBB`.
    pub color: u32,
    pub style: TextStyle,
}

/// How tall a text's letters (H, or alef) stand, as a share of its size.
pub const LETTERS: f64 = 0.62;

impl TextItem {
    pub fn rgb(&self) -> u32 {
        self.color & 0xFF_FFFF
    }

    /// The colour of its outline or box: white behind dark text, else black.
    pub fn back(&self) -> u32 {
        let (r, g, b) = (
            self.rgb() >> 16 & 0xFF,
            self.rgb() >> 8 & 0xFF,
            self.rgb() & 0xFF,
        );
        if r * 299 + g * 587 + b * 114 < 60_000 {
            0xFFFFFF
        } else {
            0x000000
        }
    }

    /// How tall its letters stand on a picture whose shorter side is `short`.
    pub fn letters(&self, short: f64) -> f64 {
        self.size * short * LETTERS
    }
}

pub const TEXT_SIZE: (f64, f64) = (0.03, 0.25);

#[derive(Debug, Clone, PartialEq)]
pub struct Music {
    pub asset: Id,
    pub volume: f64,
    pub fade_out: bool,
}

/// Length of the music's fade at the end.
pub const MUSIC_FADE: f64 = 2.0;

/// A layer's width, as a share of the picture's.
pub const LAYER_SIZE: (f64, f64) = (0.05, 1.0);
/// How long a picture put on top of the video stays at first.
const PICTURE_LENGTH: f64 = 5.0;

/// A video, picture or GIF on top of the video, for a time. Later layers
/// are on top of earlier ones; texts are on top of them all.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub id: Id,
    pub asset: Id,
    /// Timeline seconds.
    pub start: f64,
    pub end: f64,
    /// Where in its file it starts: a video's own time, a GIF's place in its
    /// loop. 0 for a still picture.
    pub from: f64,
    /// Its centre, as a fraction of the picture.
    pub x: f64,
    pub y: f64,
    /// Its width, as a share of the picture's width; its height follows.
    pub size: f64,
    /// `0..=2`, for a video with sound.
    pub volume: f64,
    /// `0..=1`.
    pub opacity: f64,
}

impl Layer {
    pub fn length(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }

    pub fn shows_at(&self, t: f64) -> bool {
        self.start <= t && t < self.end
    }

    /// Where in its file it is at timeline time `t`.
    pub fn file_time(&self, t: f64, asset: &Asset) -> f64 {
        let into = (t - self.start).clamp(0.0, self.length());
        match asset.kind {
            AssetKind::Video => self.from + into,
            AssetKind::Gif if asset.duration > 0.0 => (self.from + into) % asset.duration,
            _ => 0.0,
        }
    }

    /// Its place on a `canvas`: left, top, width and height in pixels, the
    /// sizes even. It may stand partly outside.
    pub fn frame(&self, (aw, ah): (u32, u32), (cw, ch): (u32, u32)) -> (i64, i64, u32, u32) {
        let even = |v: f64| ((v / 2.0).round() as u32 * 2).max(2);
        let w = even(self.size * f64::from(cw));
        let h = even(f64::from(w) * f64::from(ah.max(1)) / f64::from(aw.max(1)));
        let x = (self.x * f64::from(cw) - f64::from(w) / 2.0).round() as i64;
        let y = (self.y * f64::from(ch) - f64::from(h) / 2.0).round() as i64;
        (x, y, w, h)
    }
}

/// One of the hook's moments: a part of a clip of the video. Picked, it
/// waits under its part; moved to the start, it is in the intro, played
/// before the video. It follows its pictures as the video is edited.
#[derive(Debug, Clone, PartialEq)]
pub struct HookMoment {
    pub id: Id,
    /// The clip it is a part of.
    pub clip: Id,
    /// The part of the clip's file, in the file's own time.
    pub start: f64,
    pub end: f64,
    /// In the intro, in the hook's order; otherwise only picked.
    pub placed: bool,
}

/// The white flash that opens a clip of the export.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Entrance {
    pub length: f64,
}

impl Entrance {
    /// How much white covers the picture `at` seconds into the clip.
    pub fn cover(&self, at: f64) -> f64 {
        if self.length <= 0.0 {
            return 0.0;
        }
        (1.0 - at / self.length).clamp(0.0, 1.0)
    }
}

/// What an export plays: the hook's moments, then the video.
#[derive(Debug, Clone, PartialEq)]
pub struct Exported {
    pub clips: Vec<EditClip>,
    /// What opens each clip.
    pub entrances: Vec<Option<Entrance>>,
    /// How many of the clips are the hook's.
    pub moments: usize,
    /// The texts, on the same pictures as on the timeline: after the hook.
    pub texts: Vec<TextItem>,
    /// What is on top of the video, after the hook too.
    pub layers: Vec<Layer>,
    /// Where the music starts: with the video, after the hook.
    pub music_start: f64,
}

impl Exported {
    pub fn length(&self) -> f64 {
        self.clips.iter().map(EditClip::length).sum()
    }

    /// Start of each clip.
    pub fn starts(&self) -> Vec<f64> {
        starts(&self.clips)
    }
}

fn starts(clips: &[EditClip]) -> Vec<f64> {
    clips
        .iter()
        .scan(0.0, |t, clip| {
            let start = *t;
            *t += clip.length();
            Some(start)
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Aspect {
    /// The first clip's own shape.
    #[default]
    Original,
    Wide,
    Tall,
    Square,
    Portrait,
}

impl Aspect {
    pub const ALL: [Self; 5] = [
        Self::Original,
        Self::Wide,
        Self::Tall,
        Self::Square,
        Self::Portrait,
    ];
}

/// How a clip of another shape is placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fit {
    #[default]
    Bars,
    Fill,
    Blur,
}

impl Fit {
    pub const ALL: [Self; 3] = [Self::Bars, Self::Fill, Self::Blur];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Quality {
    P720,
    #[default]
    P1080,
    P2160,
}

impl Quality {
    pub const ALL: [Self; 3] = [Self::P720, Self::P1080, Self::P2160];

    fn short_side(self) -> u32 {
        match self {
            Self::P720 => 720,
            Self::P1080 => 1080,
            Self::P2160 => 2160,
        }
    }
}

/// Everything undo can bring back.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Timeline {
    pub clips: Vec<EditClip>,
    pub texts: Vec<TextItem>,
    pub music: Option<Music>,
    pub aspect: Aspect,
    pub fit: Fit,
    pub quality: Quality,
    /// Parts of the video played before it, in the order they play.
    pub hook: Vec<HookMoment>,
    /// Videos and pictures on top of the video; the last is uppermost.
    pub layers: Vec<Layer>,
}

/// Edit's media and timeline. Like everything opened, it lasts only while
/// Cliptera runs.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EditProject {
    pub assets: Vec<Asset>,
    pub timeline: Timeline,
    pub next_id: Id,
}

impl EditProject {
    pub fn new_id(&mut self) -> Id {
        self.next_id += 1;
        self.next_id
    }

    pub fn asset(&self, id: Id) -> Option<&Asset> {
        self.assets.iter().find(|a| a.id == id)
    }

    pub fn clip(&self, id: Id) -> Option<&EditClip> {
        self.timeline.clips.iter().find(|c| c.id == id)
    }

    pub fn text(&self, id: Id) -> Option<&TextItem> {
        self.timeline.texts.iter().find(|t| t.id == id)
    }

    pub fn layer(&self, id: Id) -> Option<&Layer> {
        self.timeline.layers.iter().find(|l| l.id == id)
    }

    /// The whole asset as a new clip at the end. `None` if it has no picture.
    pub fn append(&mut self, asset: Id) -> Option<Id> {
        let (has_video, duration) = self
            .asset(asset)
            .filter(|a| !a.is_picture())
            .map(|a| (a.has_video(), a.duration))?;
        if !has_video || duration < MIN_LENGTH {
            return None;
        }
        let id = self.new_id();
        self.timeline.clips.push(EditClip {
            id,
            asset,
            end: duration,
            ..EditClip::default()
        });
        Some(id)
    }

    /// Cuts the clip at `t` in two; returns the second one.
    pub fn split(&mut self, t: f64) -> Option<Id> {
        let (index, at) = self.timeline.locate(t)?;
        let clip = &self.timeline.clips[index];
        if at < MIN_LENGTH || clip.length() - at < MIN_LENGTH {
            return None;
        }
        let cut = clip.start + at * clip.speed;
        let id = self.new_id();
        let first = &mut self.timeline.clips[index];
        let mut second = first.clone();
        second.id = id;
        second.start = cut;
        second.fade_in = 0.0;
        first.end = cut;
        first.fade_out = 0.0;
        let first = first.id;
        self.timeline.clips.insert(index + 1, second);
        // The hook's moments after the cut are now the second clip's; one
        // across it becomes two, which play on without a flash.
        let mut hook = Vec::with_capacity(self.timeline.hook.len());
        for mut moment in std::mem::take(&mut self.timeline.hook) {
            if moment.clip == first && moment.end > cut {
                if moment.start >= cut {
                    moment.clip = id;
                } else {
                    let rest = HookMoment {
                        id: self.new_id(),
                        clip: id,
                        start: cut,
                        end: moment.end,
                        placed: moment.placed,
                    };
                    moment.end = cut;
                    hook.push(moment);
                    hook.push(rest);
                    continue;
                }
            }
            hook.push(moment);
        }
        self.timeline.hook = hook;
        Some(id)
    }

    pub fn duplicate(&mut self, id: Id) -> Option<Id> {
        if let Some(index) = self.timeline.clips.iter().position(|c| c.id == id) {
            let new = self.new_id();
            let copy = EditClip {
                id: new,
                ..self.timeline.clips[index].clone()
            };
            self.timeline.clips.insert(index + 1, copy);
            return Some(new);
        }
        if let Some(layer) = self.layer(id) {
            let mut copy = layer.clone();
            copy.id = self.new_id();
            copy.x = (copy.x + 0.05).min(0.95);
            copy.y = (copy.y + 0.05).min(0.95);
            let id = copy.id;
            self.timeline.layers.push(copy);
            return Some(id);
        }
        let mut copy = self.text(id)?.clone();
        copy.id = self.new_id();
        copy.y = (copy.y + 0.1).min(0.95);
        let id = copy.id;
        self.timeline.texts.push(copy);
        Some(id)
    }

    /// Puts `asset`, a video or a picture, on top of the video from `at`: a
    /// video for as long as it lasts, a picture for a few seconds, within
    /// the video. Its id; `None` without a video to put it on, or a picture
    /// to show.
    pub fn add_layer(&mut self, asset: Id, at: f64) -> Option<Id> {
        let total = self.timeline.length();
        let (wide, tall) = self.canvas();
        let asset = self.asset(asset).filter(|a| a.has_video())?;
        if total < MIN_LENGTH || (asset.kind == AssetKind::Video && asset.duration < MIN_LENGTH) {
            return None;
        }
        let wanted = match asset.kind {
            AssetKind::Video => asset.duration,
            _ => PICTURE_LENGTH,
        };
        let mut start = at.clamp(0.0, total);
        // At the very end there would be nothing to see.
        if total - start < wanted.min(1.0) {
            start = (total - wanted.min(total)).max(0.0);
        }
        let end = (start + wanted).min(total).max(start + MIN_LENGTH);
        // A video as a picture in the picture, a picture a little smaller;
        // either fits in the height.
        let (aw, ah) = asset.size.unwrap_or((16, 9));
        let fits = 0.9 * f64::from(tall) * f64::from(aw) / (f64::from(wide) * f64::from(ah.max(1)));
        let size: f64 = match asset.kind {
            AssetKind::Video => 0.4,
            _ => 0.3,
        };
        let (asset, has_audio) = (asset.id, asset.has_audio);
        let id = self.new_id();
        self.timeline.layers.push(Layer {
            id,
            asset,
            start,
            end,
            from: 0.0,
            x: 0.5,
            y: 0.5,
            size: size.min(fits).clamp(LAYER_SIZE.0, LAYER_SIZE.1),
            volume: if has_audio { 1.0 } else { 0.0 },
            opacity: 1.0,
        });
        Some(id)
    }

    /// Times a layer: slid along when both ends move together, trimmed
    /// otherwise. A video trimmed at its start starts later in its file, and
    /// never runs past the file's end.
    pub fn time_layer(&mut self, id: Id, start: f64, end: f64) -> bool {
        let Some(asset) = self
            .layer(id)
            .and_then(|l| self.asset(l.asset))
            .map(|a| (a.kind, a.duration))
        else {
            return false;
        };
        let Some(layer) = self.timeline.layers.iter_mut().find(|l| l.id == id) else {
            return false;
        };
        let before = layer.clone();
        let (mut start, mut end) = (start.max(0.0), end);
        let slid = ((start - layer.start) - (end - layer.end)).abs() < 1e-6;
        if slid {
            end = start + layer.length();
        } else {
            let mut from = layer.from + (start - layer.start);
            if asset.0 == AssetKind::Video && from < 0.0 {
                start -= from;
                from = 0.0;
            }
            if asset.0 == AssetKind::Gif && asset.1 > 0.0 {
                from = from.rem_euclid(asset.1);
            }
            if asset.0 != AssetKind::Image {
                layer.from = from;
            }
            end = end.max(start + MIN_LENGTH);
        }
        if asset.0 == AssetKind::Video {
            end = end.min(start + (asset.1 - layer.from).max(MIN_LENGTH));
        }
        layer.start = start;
        layer.end = end.max(start + MIN_LENGTH);
        *layer != before
    }

    /// Places a layer on the picture: its centre and its width.
    pub fn place_layer(&mut self, id: Id, x: f64, y: f64, size: f64) -> bool {
        let Some(layer) = self.timeline.layers.iter_mut().find(|l| l.id == id) else {
            return false;
        };
        let before = layer.clone();
        layer.x = x.clamp(0.0, 1.0);
        layer.y = y.clamp(0.0, 1.0);
        layer.size = size.clamp(LAYER_SIZE.0, LAYER_SIZE.1);
        *layer != before
    }

    /// Moves an edge of a clip by timeline seconds, within its file.
    pub fn trim(&mut self, id: Id, start_by: f64, end_by: f64) -> bool {
        let Some(limit) = self
            .clip(id)
            .and_then(|c| self.asset(c.asset))
            .map(|a| a.duration)
        else {
            return false;
        };
        let Some(clip) = self.timeline.clips.iter_mut().find(|c| c.id == id) else {
            return false;
        };
        let shortest = MIN_LENGTH * clip.speed;
        let before = (clip.start, clip.end);
        clip.start = (clip.start + start_by * clip.speed)
            .min(clip.end - shortest)
            .max(0.0);
        clip.end = (clip.end + end_by * clip.speed)
            .max(clip.start + shortest)
            .min(limit);
        before != (clip.start, clip.end)
    }

    /// A new text at `at`, in `color`.
    pub fn add_text(&mut self, at: f64, color: u32) -> Id {
        let id = self.new_id();
        let start = at.max(0.0);
        let mut end = start + TEXT_LENGTH;
        let total = self.timeline.length();
        // Text beyond the last clip would never be shown.
        if total > 0.0 && end > total {
            end = total.max(start + MIN_LENGTH);
        }
        self.timeline.texts.push(TextItem {
            id,
            text: "Your text".into(),
            start,
            end,
            x: 0.5,
            y: 0.8,
            size: 0.09,
            color,
            style: TextStyle::Outline,
        });
        id
    }

    /// Picks the part of the video between `from` and `to` (timeline
    /// seconds) for the hook: a moment for each clip it crosses, less what
    /// the hook already has, each waiting under its part to be moved to the
    /// start. Their ids, none if there is nothing new.
    pub fn add_to_hook(&mut self, from: f64, to: f64) -> Vec<Id> {
        let timeline = &self.timeline;
        let (from, to) = (from.max(0.0), to.min(timeline.length()));
        let mut parts = Vec::new();
        for (clip, start) in timeline.clips.iter().zip(timeline.starts()) {
            let (a, b) = (from.max(start), to.min(start + clip.length()));
            if b - a < MIN_LENGTH {
                continue;
            }
            // In the file's own time.
            let mut free = vec![(
                clip.start + (a - start) * clip.speed,
                clip.start + (b - start) * clip.speed,
            )];
            for taken in timeline.hook.iter().filter(|m| m.clip == clip.id) {
                free = free
                    .into_iter()
                    .flat_map(|(s, e)| [(s, e.min(taken.start)), (s.max(taken.end), e)])
                    .filter(|(s, e)| e > s)
                    .collect();
            }
            parts.extend(
                free.into_iter()
                    .filter(|(s, e)| (e - s) / clip.speed >= MIN_LENGTH)
                    .map(|(s, e)| (clip.id, s, e)),
            );
        }
        let mut ids = Vec::new();
        for (clip, start, end) in parts {
            let id = self.new_id();
            ids.push(id);
            self.timeline.hook.push(HookMoment {
                id,
                clip,
                start,
                end,
                placed: false,
            });
        }
        ids
    }

    /// Keeps the hook on its pictures after any change to the video: a
    /// moment trimmed with its clip is cut to what is left, one whose
    /// pictures are gone goes with them.
    pub fn settle_hook(&mut self) {
        let clips = &self.timeline.clips;
        self.timeline.hook.retain_mut(|moment| {
            let Some(clip) = clips.iter().find(|c| c.id == moment.clip) else {
                return false;
            };
            moment.start = moment.start.max(clip.start);
            moment.end = moment.end.min(clip.end);
            (moment.end - moment.start) / clip.speed >= MIN_LENGTH - 1e-9
        });
    }

    /// The hook's moments with their clips' looks and sound, then the video.
    /// Texts and music stay with the video's pictures, after the hook.
    pub fn exported(&self) -> Exported {
        let timeline = &self.timeline;
        let mut clips = Vec::new();
        let mut entrances = Vec::new();
        let mut last: Option<f64> = None;
        for moment in timeline.intro() {
            let (Some(clip), Some((from, to))) =
                (self.clip(moment.clip), timeline.moment_span(moment))
            else {
                continue;
            };
            let clip = EditClip {
                start: moment.start,
                end: moment.end,
                fade_in: 0.0,
                fade_out: 0.0,
                ..clip.clone()
            };
            // The first catches the eye at once; one that goes on where the
            // last ended needs no flash.
            let flash = last.is_some_and(|end| (end - from).abs() > 1e-6);
            entrances.push(flash.then(|| entrance(&clip)));
            last = Some(to);
            clips.push(clip);
        }
        let moments = clips.len();
        let hook: f64 = clips.iter().map(EditClip::length).sum();
        for (n, clip) in timeline.clips.iter().enumerate() {
            entrances.push((n == 0 && moments > 0).then(|| entrance(clip)));
            clips.push(clip.clone());
        }
        let mut texts = timeline.texts.clone();
        for text in &mut texts {
            text.start += hook;
            text.end += hook;
        }
        let mut layers = timeline.layers.clone();
        for layer in &mut layers {
            layer.start += hook;
            layer.end += hook;
        }
        Exported {
            clips,
            entrances,
            moments,
            texts,
            layers,
            music_start: hook,
        }
    }

    /// The exported frame size. Original never enlarges the first clip.
    pub fn canvas(&self) -> (u32, u32) {
        self.sized(self.timeline.quality.short_side(), false)
    }

    /// A smaller canvas of the same shape, for the preview: a larger one
    /// when it fills the screen.
    pub fn preview_canvas(&self, large: bool) -> (u32, u32) {
        self.sized(if large { 720 } else { 360 }, true)
    }

    fn sized(&self, short: u32, enlarge: bool) -> (u32, u32) {
        let (w, h) = match self.timeline.aspect {
            Aspect::Wide => (16, 9),
            Aspect::Tall => (9, 16),
            Aspect::Square => (1, 1),
            Aspect::Portrait => (4, 5),
            Aspect::Original => self
                .timeline
                .clips
                .first()
                .and_then(|c| {
                    let (w, h) = self.asset(c.asset)?.size?;
                    Some(if c.rotation % 2 == 1 { (h, w) } else { (w, h) })
                })
                .filter(|(w, h)| *w > 0 && *h > 0)
                .unwrap_or((16, 9)),
        };
        let narrow = w.min(h);
        let short = if self.timeline.aspect == Aspect::Original && !enlarge && narrow >= 16 {
            short.min(narrow)
        } else {
            short
        };
        let scale = f64::from(short) / f64::from(narrow);
        let even = |v: u32| (((f64::from(v) * scale) / 2.0).round() as u32 * 2).max(2);
        (even(w), even(h))
    }

    /// The videos' own rate. No setting changes it; where clips differ, the
    /// fastest one's, so that none loses a frame.
    pub fn frame_rate(&self) -> Rational {
        self.timeline
            .clips
            .iter()
            .filter_map(|c| self.asset(c.asset)?.frame_rate)
            .filter(|r| (1.0..=1000.0).contains(&r.as_f64()))
            .max_by(|a, b| a.as_f64().total_cmp(&b.as_f64()))
            .unwrap_or(rate(30))
    }

    /// Takes media out of the project, with all that was made from it.
    pub fn remove_assets(&mut self, gone: impl Fn(Id) -> bool) {
        self.assets.retain(|a| !gone(a.id));
        self.drop_orphans();
    }

    /// Drops clips, layers and music whose file is no longer in the project.
    pub fn drop_orphans(&mut self) {
        let known: Vec<Id> = self.assets.iter().map(|a| a.id).collect();
        self.timeline.clips.retain(|c| known.contains(&c.asset));
        self.timeline.layers.retain(|l| known.contains(&l.asset));
        self.settle_hook();
        if self
            .timeline
            .music
            .as_ref()
            .is_some_and(|m| !known.contains(&m.asset))
        {
            self.timeline.music = None;
        }
    }
}

/// A flash that is over within half of `clip`.
fn entrance(clip: &EditClip) -> Entrance {
    Entrance {
        length: HOOK_ENTRANCE.min(clip.length() / 2.0),
    }
}

fn rate(n: u32) -> Rational {
    Rational {
        numerator: n,
        denominator: 1,
    }
}

impl Timeline {
    pub fn length(&self) -> f64 {
        self.clips.iter().map(EditClip::length).sum()
    }

    /// The part of the timeline one of the hook's moments was taken from.
    pub fn moment_span(&self, moment: &HookMoment) -> Option<(f64, f64)> {
        let index = self.clips.iter().position(|c| c.id == moment.clip)?;
        let clip = &self.clips[index];
        let start: f64 = self.clips[..index].iter().map(EditClip::length).sum();
        Some((
            start + (moment.start - clip.start) / clip.speed,
            start + (moment.end - clip.start) / clip.speed,
        ))
    }

    /// The moments moved to the start, in the order they play.
    pub fn intro(&self) -> impl Iterator<Item = &HookMoment> {
        self.hook.iter().filter(|m| m.placed)
    }

    /// How long a moment plays.
    pub fn moment_length(&self, moment: &HookMoment) -> f64 {
        self.moment_span(moment).map_or(0.0, |(from, to)| to - from)
    }

    /// How long the hook plays: its moments at the start.
    pub fn hook_length(&self) -> f64 {
        self.intro().map(|m| self.moment_length(m)).sum()
    }

    /// Moves one of the intro's moments one place in its order.
    pub fn nudge_moment(&mut self, id: Id, later: bool) -> bool {
        let placed: Vec<usize> = (0..self.hook.len())
            .filter(|&i| self.hook[i].placed)
            .collect();
        let Some(at) = placed.iter().position(|&i| self.hook[i].id == id) else {
            return false;
        };
        let other = if later { at + 1 } else { at.wrapping_sub(1) };
        let Some(&other) = placed.get(other) else {
            return false;
        };
        self.hook.swap(placed[at], other);
        true
    }

    /// Where a moment dragged along the hook's row was dropped, its left
    /// edge at `at` seconds: at the start, among the intro's moments or no
    /// more than `reach` seconds after them, it plays in the place it was
    /// dropped; further along it is only picked again, back under its part.
    pub fn place_moment(&mut self, id: Id, at: f64, reach: f64) -> bool {
        let Some(index) = self.hook.iter().position(|m| m.id == id) else {
            return false;
        };
        let before = self.hook.clone();
        let mut moment = self.hook.remove(index);
        let length = self.moment_length(&moment);
        let others: Vec<(usize, f64)> = (0..self.hook.len())
            .filter(|&i| self.hook[i].placed)
            .map(|i| (i, self.moment_length(&self.hook[i])))
            .collect();
        let intro: f64 = others.iter().map(|(_, l)| l).sum();
        if at.max(0.0) <= intro + reach {
            // Before the first whose middle is after the dropped one's.
            let middle = at.max(0.0) + length / 2.0;
            let mut start = 0.0;
            let mut put = self.hook.len();
            for (i, l) in others {
                if start + l / 2.0 >= middle {
                    put = i;
                    break;
                }
                start += l;
            }
            moment.placed = true;
            self.hook.insert(put, moment);
        } else {
            moment.placed = false;
            self.hook.insert(index.min(self.hook.len()), moment);
        }
        self.hook != before
    }

    /// Start of each clip.
    pub fn starts(&self) -> Vec<f64> {
        starts(&self.clips)
    }

    /// The clip playing at `t` and how far into it that is. The end of the
    /// timeline belongs to the last clip.
    pub fn locate(&self, t: f64) -> Option<(usize, f64)> {
        let mut left = t.max(0.0);
        let last = self.clips.len().checked_sub(1)?;
        for (i, clip) in self.clips.iter().enumerate() {
            let length = clip.length();
            if left < length || i == last {
                return Some((i, left.min(length)));
            }
            left -= length;
        }
        None
    }

    /// Timeline time → time in the clips played one after another at normal
    /// speed, which is what the preview player plays.
    pub fn to_sequence(&self, t: f64) -> f64 {
        let Some((index, at)) = self.locate(t) else {
            return 0.0;
        };
        let before: f64 = self.clips[..index].iter().map(|c| c.end - c.start).sum();
        before + at * self.clips[index].speed
    }

    pub fn from_sequence(&self, s: f64) -> f64 {
        let mut left = s.max(0.0);
        let mut t = 0.0;
        for clip in &self.clips {
            let span = clip.end - clip.start;
            if left < span {
                return t + left / clip.speed;
            }
            left -= span;
            t += clip.length();
        }
        t
    }

    /// Puts the clip where a drag dropped it: before the first other clip
    /// whose middle is after `t`.
    pub fn move_clip(&mut self, id: Id, t: f64) -> bool {
        let Some(from) = self.clips.iter().position(|c| c.id == id) else {
            return false;
        };
        let clip = self.clips.remove(from);
        let mut start = 0.0;
        let mut to = self.clips.len();
        for (i, other) in self.clips.iter().enumerate() {
            if t < start + other.length() / 2.0 {
                to = i;
                break;
            }
            start += other.length();
        }
        self.clips.insert(to, clip);
        to != from
    }

    /// Moves the clip one place.
    pub fn nudge(&mut self, id: Id, right: bool) -> bool {
        let Some(from) = self.clips.iter().position(|c| c.id == id) else {
            return false;
        };
        let to = if right {
            from + 1
        } else {
            from.wrapping_sub(1)
        };
        if to >= self.clips.len() {
            return false;
        }
        self.clips.swap(from, to);
        true
    }

    /// Row for each text, so that texts shown together don't cover each other
    /// on the timeline.
    pub fn text_rows(&self) -> Vec<usize> {
        rows(self.texts.iter().map(|t| (t.start, t.end)))
    }

    /// Row for each layer, likewise.
    pub fn layer_rows(&self) -> Vec<usize> {
        rows(self.layers.iter().map(|l| (l.start, l.end)))
    }
}

/// Rows for spans of time, so that none covers another.
fn rows(spans: impl Iterator<Item = (f64, f64)>) -> Vec<usize> {
    let spans: Vec<(f64, f64)> = spans.collect();
    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by(|a, b| spans[*a].0.total_cmp(&spans[*b].0));
    let mut rows = vec![0; spans.len()];
    let mut free_at: Vec<f64> = Vec::new();
    for i in order {
        let (start, end) = spans[i];
        let row = match free_at.iter().position(|free| *free <= start + 1e-6) {
            Some(row) => row,
            None => {
                free_at.push(0.0);
                free_at.len() - 1
            }
        };
        free_at[row] = end;
        rows[i] = row;
    }
    rows
}

/// Typed text as it is kept: one line, no control characters.
pub fn clean_text(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(MAX_TEXT_CHARS)
        .collect()
}

/// The texts shown within `from..to`, as a document starting at `from`.
/// `None` when there are none.
/// The ASS document of the texts shown between `from` and `to`, or `None`.
/// Text with Arabic letters is set in the Arabic font of `fonts`, other
/// text in the English one; FFmpeg must be given both.
pub fn texts_ass(
    texts: &[TextItem],
    (from, to): (f64, f64),
    (w, h): (u32, u32),
    fonts: Fonts,
) -> Option<String> {
    let short = f64::from(w.min(h));
    let mut events = String::new();
    for text in texts {
        let (start, end) = (text.start.max(from) - from, text.end.min(to) - from);
        let shown = clean(&text.text);
        if end - start < 0.01 || shown.is_empty() {
            continue;
        }
        let face = fonts.face_for(&text.text);
        let letters = text.letters(short);
        let style = match text.style {
            TextStyle::Outline => "Outline",
            TextStyle::Box => "Box",
            TextStyle::Plain => "Plain",
        };
        let border = match text.style {
            TextStyle::Outline => letters * OUTLINE,
            TextStyle::Box => letters * PADDING,
            TextStyle::Plain => 0.0,
        };
        events.push_str(&format!(
            "Dialogue: 0,{},{},{style},,0,0,0,,{{\\an5\\pos({:.1},{:.1})\\fn{}\\fs{:.1}\\bord{border:.1}\
             \\c{}\\3c{}}}{shown}\n",
            stamp(start),
            stamp(end),
            text.x * f64::from(w),
            text.y * f64::from(h),
            face.family,
            letters * face.line / face.letter,
            bgr(text.rgb()),
            bgr(text.back()),
        ));
    }
    if events.is_empty() {
        return None;
    }
    let margin = (f64::from(w) * 0.03) as u32;
    let font = fonts.latin.face().family;
    // The fonts are drawn as they are: nothing asks for bold.
    let style = |name: &str, border: u32| {
        format!(
            "Style: {name},{font},48,&H00FFFFFF,&H00FFFFFF,&H00000000,&H00000000,0,0,0,0,100,100,\
             0,0,{border},0,0,5,{margin},{margin},0,-1\n"
        )
    };
    Some(format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {w}\nPlayResY: {h}\nWrapStyle: 0\n\
         ScaledBorderAndShadow: yes\n\n[V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, \
         BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, \
         BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         {}{}{}\n[Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n{events}",
        style("Outline", 1),
        style("Box", 3),
        style("Plain", 1),
    ))
}

/// A text's outline, and the room around it in its box, as shares of how tall
/// its letters stand.
pub const OUTLINE: f64 = 0.1;
pub const PADDING: f64 = 0.25;

/// ASS colours are blue-green-red.
fn bgr(rgb: u32) -> String {
    let (r, g, b) = (rgb >> 16 & 0xff, rgb >> 8 & 0xff, rgb & 0xff);
    format!("&H{b:02X}{g:02X}{r:02X}&")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn asset(id: Id, duration: f64, size: (u32, u32)) -> Asset {
        Asset {
            id,
            path: format!("/v/{id}.mp4").into(),
            name: format!("{id}.mp4"),
            duration,
            kind: AssetKind::Video,
            size: Some(size),
            frame_rate: Rational::new(30, 1),
            has_audio: true,
            kept: None,
        }
    }

    /// Two clips of 10 s and 6 s.
    fn project() -> (EditProject, Id, Id) {
        let mut p = EditProject {
            assets: vec![asset(1, 10.0, (1920, 1080)), asset(2, 6.0, (720, 1280))],
            next_id: 2,
            ..Default::default()
        };
        let a = p.append(1).unwrap();
        let b = p.append(2).unwrap();
        (p, a, b)
    }

    #[test]
    fn splitting_keeps_every_second_and_the_outer_fades() {
        let (mut p, a, _) = project();
        p.timeline.clips[0].speed = 2.0;
        p.timeline.clips[0].fade_in = 1.0;
        p.timeline.clips[0].fade_out = 1.0;
        assert_eq!(p.timeline.length(), 11.0);
        let second = p.split(2.0).unwrap();
        assert_eq!(p.timeline.length(), 11.0);
        let (first, second) = (p.clip(a).unwrap(), p.clip(second).unwrap());
        assert_eq!((first.start, first.end), (0.0, 4.0));
        assert_eq!((second.start, second.end), (4.0, 10.0));
        assert_eq!((first.fade_in, first.fade_out), (1.0, 0.0));
        assert_eq!((second.fade_in, second.fade_out), (0.0, 1.0));
        // Not at an edge, and not on an empty timeline.
        assert_eq!(p.split(0.01), None);
        assert_eq!(p.split(11.0), None);
        assert_eq!(EditProject::default().split(1.0), None);
    }

    #[test]
    fn trimming_stays_inside_the_file_and_never_empties_a_clip() {
        let (mut p, a, _) = project();
        assert!(!p.trim(a, -3.0, 5.0), "already the whole file");
        assert!(p.trim(a, 2.0, -1.0));
        assert_eq!(p.clip(a).unwrap().length(), 7.0);
        p.trim(a, 100.0, 0.0);
        assert!((p.clip(a).unwrap().length() - MIN_LENGTH).abs() < 1e-9);
        p.trim(a, 0.0, 100.0);
        assert_eq!(p.clip(a).unwrap().end, 10.0);
        // Sped up, a timeline second is two in the file.
        p.timeline.clips[1].speed = 2.0;
        let b = p.timeline.clips[1].id;
        p.trim(b, 1.0, 0.0);
        assert_eq!(p.clip(b).unwrap().start, 2.0);
    }

    #[test]
    fn dragging_and_nudging_reorder() {
        let (mut p, a, b) = project();
        let order = |p: &EditProject| p.timeline.clips.iter().map(|c| c.id).collect::<Vec<_>>();
        assert!(!p.timeline.move_clip(a, 2.0), "dropped where it was");
        assert!(p.timeline.move_clip(a, 8.0));
        assert_eq!(order(&p), [b, a]);
        assert!(p.timeline.nudge(a, false));
        assert_eq!(order(&p), [a, b]);
        assert!(!p.timeline.nudge(a, false) && !p.timeline.nudge(b, true));
    }

    #[test]
    fn time_maps_to_the_played_sequence_and_back() {
        let (mut p, ..) = project();
        p.timeline.clips[0].start = 4.0;
        p.timeline.clips[0].speed = 2.0;
        // 3 s of timeline from 6 s of file, then 6 s.
        for (t, s) in [(0.0, 0.0), (1.5, 3.0), (3.0, 6.0), (5.0, 8.0), (9.0, 12.0)] {
            assert!((p.timeline.to_sequence(t) - s).abs() < 1e-9, "{t}");
            assert!((p.timeline.from_sequence(s) - t).abs() < 1e-9, "{s}");
        }
        assert_eq!(p.timeline.to_sequence(99.0), 12.0);
        assert_eq!(p.timeline.locate(3.0), Some((1, 0.0)));
        assert_eq!(p.timeline.locate(99.0), Some((1, 6.0)));
        assert_eq!(p.timeline.starts(), [0.0, 3.0]);
    }

    #[test]
    fn canvases_are_even_and_original_never_enlarges() {
        let (mut p, ..) = project();
        assert_eq!(p.canvas(), (1920, 1080));
        p.timeline.quality = Quality::P2160;
        assert_eq!(p.canvas(), (1920, 1080));
        p.timeline.aspect = Aspect::Tall;
        assert_eq!(p.canvas(), (2160, 3840));
        p.timeline.quality = Quality::P720;
        p.timeline.aspect = Aspect::Portrait;
        assert_eq!(p.canvas(), (720, 900));
        assert_eq!(p.preview_canvas(false), (360, 450));
        assert_eq!(p.preview_canvas(true), (720, 900));
        p.timeline.aspect = Aspect::Original;
        p.timeline.clips[0].rotation = 1;
        assert_eq!(p.canvas(), (720, 1280));
        p.assets[0].size = Some((853, 479));
        let (w, h) = p.canvas();
        assert!(w % 2 == 0 && h % 2 == 0);
        assert_eq!(EditProject::default().canvas(), (16 * 1080 / 9, 1080));
    }

    #[test]
    fn fades_never_overlap() {
        let mut clip = EditClip {
            end: 2.0,
            fade_in: 3.0,
            fade_out: 1.0,
            ..Default::default()
        };
        assert_eq!(clip.fades(), (1.5, 0.5));
        assert_eq!(clip.fade_level(0.75), 0.5);
        assert_eq!(clip.fade_level(2.0), 0.0);
        clip.reset();
        assert_eq!(clip.fade_level(0.0), 1.0);
        assert_eq!(clip.end, 2.0, "the cut stays");
    }

    #[test]
    fn texts_cannot_inject_markup_and_are_shifted_into_their_part() {
        let (mut p, ..) = project();
        let id = p.add_text(4.0, 0xFFFFFF);
        p.timeline.texts[0].text = "{\\p1}hi\\N\nDialogue: x".into();
        assert_eq!(p.text(id).unwrap().end, 7.0);
        let fonts = Fonts::default();
        let doc = texts_ass(&p.timeline.texts, (5.0, 10.0), (1080, 1920), fonts).unwrap();
        assert!(
            doc.contains("Dialogue: 0,0:00:00.00,0:00:02.00,Outline"),
            "{doc}"
        );
        assert!(doc.ends_with("}p1hiNDialogue: x\n"), "{doc}");
        assert_eq!(doc.matches("\nDialogue: ").count(), 1);
        assert!(doc.contains("\\pos(540.0,1536.0)"));
        assert_eq!(
            texts_ass(&p.timeline.texts, (7.0, 9.0), (1080, 1920), fonts),
            None
        );
        p.timeline.texts[0].text = "  ".into();
        assert_eq!(
            texts_ass(&p.timeline.texts, (0.0, 9.0), (1080, 1920), fonts),
            None
        );
    }

    #[test]
    fn texts_take_their_language_s_font_and_stand_as_tall_in_any() {
        use crate::domain::fonts::{ArabicFont, LatinFont};
        let (mut p, ..) = project();
        p.add_text(0.0, 0xFFE52C);
        p.add_text(0.0, 0x111111);
        p.timeline.texts[1].text = "يلا نبدأ".into();
        p.timeline.texts[1].style = TextStyle::Box;
        let fonts = Fonts {
            latin: LatinFont::Anton,
            arabic: ArabicFont::Cairo,
        };
        let doc = texts_ass(&p.timeline.texts, (0.0, 3.0), (1080, 1920), fonts).unwrap();
        let events: Vec<&str> = doc.lines().filter(|l| l.starts_with("Dialogue")).collect();
        // 0.09 × 1080 × 0.62 = 60.3 px letters: Anton's line is 1.733 of
        // its 0.859 tall letters, Cairo's 1.883 of 0.703.
        assert!(
            events[0].contains("\\fnAnton\\fs121.6\\bord6.0\\c&H2CE5FF&\\3c&H000000&"),
            "{doc}"
        );
        assert!(
            events[1].contains("\\fnCairo ExtraBold\\fs161.4\\bord15.1"),
            "{doc}"
        );
        // Dark text has a light outline or box.
        assert!(events[1].contains("\\c&H111111&\\3c&HFFFFFF&"), "{doc}");
        assert!(doc.contains("Style: Outline,Anton,48,"), "{doc}");
    }

    #[test]
    fn overlapping_texts_get_their_own_rows() {
        let (mut p, ..) = project();
        p.add_text(0.0, 0xFFFFFF);
        p.add_text(1.0, 0xFFFFFF);
        p.add_text(3.0, 0xFFFFFF);
        assert_eq!(p.timeline.text_rows(), [0, 1, 0]);
        // Never past the last clip.
        p.add_text(15.0, 0xFFFFFF);
        assert_eq!(p.timeline.texts[3].end, 16.0);
    }

    #[test]
    fn hook_moments_are_parts_of_the_video_that_stays_as_it_is() {
        let (mut p, a, b) = project();
        p.timeline.clips[0].speed = 2.0;
        p.timeline.clips[0].filter = Filter::Warm;
        // 5 s of the first clip at double speed, then 6 s of the second.
        assert_eq!(p.timeline.length(), 11.0);
        let video = p.timeline.clips.clone();
        let ids = p.add_to_hook(4.0, 6.0);
        assert_eq!(ids.len(), 2, "one moment for each clip crossed");
        assert_eq!(p.timeline.clips, video, "the video is untouched");
        let first = &p.timeline.hook[0];
        assert_eq!((first.clip, first.start, first.end), (a, 8.0, 10.0));
        assert_eq!(p.timeline.moment_span(first), Some((4.0, 5.0)));
        let second = &p.timeline.hook[1];
        assert_eq!((second.clip, second.start, second.end), (b, 0.0, 1.0));
        assert_eq!(
            p.timeline.hook_length(),
            0.0,
            "picked, not yet at the start"
        );
        assert_eq!(p.exported().moments, 0);
        // Dropped at the start they play first, in the order dropped.
        assert!(
            !p.timeline.place_moment(ids[0], 3.0, 1.0),
            "not at the start"
        );
        assert!(p.timeline.place_moment(ids[0], 0.8, 1.0));
        assert!(p.timeline.place_moment(ids[1], 1.6, 1.0));
        assert!((p.timeline.hook_length() - 2.0).abs() < 1e-9);
        assert!(!p.timeline.place_moment(ids[1], 1.1, 1.0), "already there");

        // What the hook already has is not taken twice, nor what is beyond
        // the end.
        assert!(p.add_to_hook(4.5, 5.5).is_empty());
        assert!(p.add_to_hook(50.0, 60.0).is_empty());
        let more = p.add_to_hook(3.0, 7.0);
        assert_eq!(more.len(), 2, "only what is around the moments");
        let spans: Vec<_> = p.timeline.hook[2..]
            .iter()
            .map(|m| p.timeline.moment_span(m).unwrap())
            .collect();
        assert_eq!(spans, [(3.0, 4.0), (6.0, 7.0)]);
        let intro = |p: &EditProject| -> Vec<Id> { p.timeline.intro().map(|m| m.id).collect() };
        assert!(p.timeline.place_moment(more[1], 0.0, 1.0));
        assert_eq!(intro(&p), [more[1], ids[0], ids[1]]);
        assert!(p.timeline.nudge_moment(more[1], true));
        assert!(!p.timeline.nudge_moment(ids[0], false));
        assert!(!p.timeline.nudge_moment(more[0], false), "not in the intro");
        assert_eq!(intro(&p), [ids[0], more[1], ids[1]]);
        // Dragged away from the start, it is only picked again.
        assert!(p.timeline.place_moment(ids[1], 9.0, 1.0));
        assert_eq!(intro(&p), [ids[0], more[1]]);
        assert!((p.timeline.hook_length() - 2.0).abs() < 1e-9);
        assert_eq!(p.timeline.hook.len(), 4);
    }

    #[test]
    fn moments_follow_their_pictures_as_the_video_is_edited() {
        let (mut p, a, b) = project();
        let ids = p.add_to_hook(2.0, 12.0);
        // Moving clips moves where the moments are, not what they are.
        assert!(p.timeline.move_clip(b, 0.0));
        p.settle_hook();
        let span = |p: &EditProject, id: Id| {
            let moment = p.timeline.hook.iter().find(|m| m.id == id)?;
            p.timeline.moment_span(moment)
        };
        assert_eq!(span(&p, ids[0]), Some((8.0, 16.0)));
        assert_eq!(span(&p, ids[1]), Some((0.0, 2.0)));
        // A split moves the part after the cut to the new clip.
        p.timeline.move_clip(a, 0.0);
        let second = p.split(8.0).unwrap();
        assert_eq!(p.timeline.hook.len(), 3);
        let after = &p.timeline.hook[1];
        assert_eq!((after.clip, after.start, after.end), (second, 8.0, 10.0));
        assert_eq!(p.timeline.moment_span(after), Some((8.0, 10.0)));
        // Trimmed with its clip, it keeps what is left; gone with it, it goes.
        p.trim(second, 1.5, 0.0);
        p.settle_hook();
        let after = &p.timeline.hook[1];
        assert_eq!((after.start, after.end), (9.5, 10.0));
        p.timeline.clips.retain(|c| c.id != b);
        p.settle_hook();
        assert_eq!(p.timeline.hook.len(), 2);
        assert!(p.timeline.hook.iter().all(|m| m.clip != b));
        // So does every moment of media taken out of the project.
        p.remove_assets(|asset| asset == 1);
        assert!(p.timeline.hook.is_empty());
    }

    #[test]
    fn the_export_plays_the_hook_then_the_video_with_its_texts_and_music() {
        let (mut p, a, _) = project();
        p.timeline.clips[0].fade_in = 1.0;
        p.add_text(4.0, 0xFFFFFF);
        assert_eq!(p.exported().moments, 0);
        assert!(p.exported().entrances.iter().all(Option::is_none));
        p.add_to_hook(0.5, 0.8);
        let mut picked = p.add_to_hook(6.0, 6.3);
        picked.extend(p.add_to_hook(1.0, 3.0));
        picked.extend(p.add_to_hook(3.0, 4.0));
        for id in picked {
            let end = p.timeline.hook_length();
            p.timeline.place_moment(id, end, 0.0);
        }
        let out = p.exported();
        assert_eq!(out.moments, 3);
        assert_eq!(out.clips.len(), 5);
        let moment = &out.clips[1];
        assert_eq!((moment.id, moment.start, moment.end), (a, 1.0, 3.0));
        assert_eq!(moment.fade_in, 0.0, "a moment starts at once");
        assert_eq!(out.clips[3].fade_in, 1.0, "the video is as it was");
        assert!((out.length() - (3.3 + 16.0)).abs() < 1e-9);
        // A flash opens each moment but the first and one that goes on
        // where the last ended, then the video.
        let flashes: Vec<Option<f64>> = out.entrances.iter().map(|e| e.map(|e| e.length)).collect();
        assert_eq!(
            flashes,
            [None, Some(HOOK_ENTRANCE), None, Some(HOOK_ENTRANCE), None]
        );
        let flash = out.entrances[1].unwrap();
        assert_eq!(flash.cover(0.0), 1.0);
        assert!((flash.cover(0.125) - 0.5).abs() < 1e-9);
        assert_eq!(flash.cover(1.0), 0.0);
        // The texts and the music stay with the video.
        assert!((out.texts[0].start - 7.3).abs() < 1e-9);
        assert!((out.music_start - 3.3).abs() < 1e-9);
    }

    #[test]
    fn frame_rate_is_the_originals_whatever_is_edited() {
        let (mut p, ..) = project();
        p.assets[1].frame_rate = Rational::new(60_000, 1001);
        assert_eq!(p.frame_rate(), Rational::new(60_000, 1001).unwrap());
        p.assets[1].frame_rate = Rational::new(120, 1);
        assert_eq!(p.frame_rate(), rate(120));
        p.assets.retain(|a| a.id == 1);
        p.drop_orphans();
        p.assets[0].frame_rate = Rational::new(24_000, 1_001);
        p.timeline.quality = Quality::P2160;
        p.timeline.aspect = Aspect::Tall;
        p.timeline.clips[0].speed = 4.0;
        assert_eq!(p.frame_rate(), Rational::new(24_000, 1_001).unwrap());
        assert_eq!(EditProject::default().frame_rate(), rate(30));
    }

    fn picture(id: Id, kind: AssetKind, duration: f64, size: (u32, u32)) -> Asset {
        Asset {
            kind,
            duration,
            has_audio: false,
            frame_rate: None,
            ..asset(id, duration, size)
        }
    }

    #[test]
    fn videos_and_pictures_go_on_top_of_the_video_within_it() {
        let (mut p, ..) = project();
        p.assets.push(asset(3, 30.0, (1280, 720)));
        p.assets.push(picture(4, AssetKind::Image, 0.0, (500, 500)));
        p.assets.push(picture(5, AssetKind::Gif, 2.0, (480, 270)));
        assert_eq!(p.append(4), None, "a picture is never a clip");
        // A video for as long as the video lasts, from the playhead.
        let pip = p.add_layer(3, 4.0).unwrap();
        let layer = p.layer(pip).unwrap();
        assert_eq!((layer.start, layer.end, layer.from), (4.0, 16.0, 0.0));
        assert_eq!(
            (layer.x, layer.y, layer.size, layer.volume),
            (0.5, 0.5, 0.4, 1.0)
        );
        // A picture for 5 s; at the very end it still shows.
        let image = p.add_layer(4, 15.9).unwrap();
        let layer = p.layer(image).unwrap();
        assert_eq!((layer.start, layer.end), (11.0, 16.0));
        assert_eq!(layer.volume, 0.0);
        // Nothing to put it on.
        let mut empty = EditProject {
            assets: p.assets.clone(),
            ..Default::default()
        };
        assert_eq!(empty.add_layer(4, 0.0), None);
        // Gone with its file.
        let gif = p.add_layer(5, 1.0).unwrap();
        p.remove_assets(|a| a == 5);
        assert_eq!(p.layer(gif), None);
        assert_eq!(p.timeline.layers.len(), 2);
    }

    #[test]
    fn a_tall_picture_fits_in_a_wide_video() {
        let (mut p, ..) = project();
        p.assets
            .push(picture(3, AssetKind::Image, 0.0, (1080, 1920)));
        let id = p.add_layer(3, 0.0).unwrap();
        let layer = p.layer(id).unwrap().clone();
        let (_, _, _, h) = layer.frame((1080, 1920), p.canvas());
        assert!(h <= 1080 * 9 / 10 + 2, "{h}");
        assert_eq!(layer.frame((1080, 1920), (1920, 1080)).2 % 2, 0);
    }

    #[test]
    fn a_layer_is_slid_or_trimmed_and_a_video_keeps_to_its_file() {
        let (mut p, ..) = project();
        p.assets.push(asset(3, 8.0, (1280, 720)));
        let id = p.add_layer(3, 2.0).unwrap();
        assert_eq!(p.layer(id).map(|l| (l.start, l.end)), Some((2.0, 10.0)));
        // Slid: the same part of the file, later.
        assert!(p.time_layer(id, 3.0, 11.0));
        let l = p.layer(id).unwrap();
        assert_eq!((l.start, l.end, l.from), (3.0, 11.0, 0.0));
        // Trimmed at the start: it starts later in its file too.
        assert!(p.time_layer(id, 5.0, 11.0));
        let l = p.layer(id).unwrap();
        assert_eq!((l.start, l.end, l.from), (5.0, 11.0, 2.0));
        // Pulled out again, no further than the file's start and end.
        assert!(p.time_layer(id, 0.0, 20.0));
        let l = p.layer(id).unwrap();
        assert_eq!((l.start, l.end, l.from), (3.0, 11.0, 0.0));
        assert!((l.file_time(4.5, &p.assets[2]) - 1.5).abs() < 1e-9);
        assert!(!p.time_layer(id, 3.0, 11.0), "nothing changed");

        // A GIF repeats; a still picture lasts as long as wanted.
        p.assets.push(picture(4, AssetKind::Gif, 2.0, (480, 270)));
        let gif = p.add_layer(4, 0.0).unwrap();
        assert!(p.time_layer(gif, 0.5, 30.0));
        let l = p.layer(gif).unwrap();
        assert_eq!((l.start, l.end, l.from), (0.5, 30.0, 0.5));
        assert!((l.file_time(2.0, &p.assets[3]) - 0.0).abs() < 1e-9);
        assert!(p.place_layer(gif, 1.5, -1.0, 5.0));
        let l = p.layer(gif).unwrap();
        assert_eq!((l.x, l.y, l.size), (1.0, 0.0, LAYER_SIZE.1));
    }

    #[test]
    fn layers_come_after_the_hook_and_copies_go_on_top() {
        let (mut p, ..) = project();
        p.assets.push(picture(3, AssetKind::Image, 0.0, (100, 100)));
        let id = p.add_layer(3, 2.0).unwrap();
        let copy = p.duplicate(id).unwrap();
        assert_eq!(p.timeline.layers.last().map(|l| l.id), Some(copy));
        assert_eq!(p.timeline.layer_rows(), [0, 1]);
        let picked = p.add_to_hook(1.0, 2.0);
        p.timeline.place_moment(picked[0], 0.0, 0.0);
        let out = p.exported();
        assert!((out.layers[0].start - 3.0).abs() < 1e-9);
        assert!((out.layers[0].end - 8.0).abs() < 1e-9);
    }
}
