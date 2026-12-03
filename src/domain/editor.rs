//! Edit: a small video editor. The timeline (clips in sequence, texts over
//! them, music under them), what can be done to it, and how one clip looks.
//! Pure data and arithmetic; times are seconds.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::captions::{clean, stamp};
use super::media::Rational;

/// Nothing on the timeline is shorter than this.
pub const MIN_LENGTH: f64 = 0.1;
pub const SPEED: (f64, f64) = (0.25, 4.0);
pub const MAX_VOLUME: f64 = 2.0;
pub const MAX_FADE: f64 = 3.0;
const TEXT_LENGTH: f64 = 3.0;
const MAX_TEXT_CHARS: usize = 120;

pub type Id = u32;

/// A file that can be put on the timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub id: Id,
    pub path: PathBuf,
    pub name: String,
    pub duration: f64,
    /// As shown, after rotation and pixel shape. `None` without a picture.
    pub size: Option<(u32, u32)>,
    pub frame_rate: Option<Rational>,
    pub has_audio: bool,
    /// Edit's own link to the file while it is on the timeline, so that
    /// deleting the original doesn't break the edit.
    #[serde(default)]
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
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
                graph.push_str(&format!(
                    ",split=2[bs{tag}][fs{tag}];\
                     [bs{tag}]scale={sw}:{sh}:force_original_aspect_ratio=increase,\
                     crop={sw}:{sh},boxblur=8:2,scale={w}:{h},setsar=1[bg{tag}];\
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
pub const TEXT_COLORS: [u32; 6] = [0xFFFFFF, 0x111111, 0xFFE52C, 0xFF4D4D, 0x3DDC84, 0x5AA9FF];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextItem {
    pub id: Id,
    pub text: String,
    /// Timeline seconds.
    pub start: f64,
    pub end: f64,
    /// Centre of the text, as a fraction of the picture.
    pub x: f64,
    pub y: f64,
    /// Line height as a fraction of the picture's shorter side.
    pub size: f64,
    /// Index into [`TEXT_COLORS`].
    pub color: usize,
    pub style: TextStyle,
}

impl TextItem {
    pub fn rgb(&self) -> u32 {
        TEXT_COLORS.get(self.color).copied().unwrap_or(0xFFFFFF)
    }

    /// The colour of its outline or box, readable against the text.
    pub fn back(&self) -> u32 {
        if self.rgb() == 0x111111 {
            0xFFFFFF
        } else {
            0x000000
        }
    }
}

pub const TEXT_SIZE: (f64, f64) = (0.03, 0.25);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Music {
    pub asset: Id,
    pub volume: f64,
    pub fade_out: bool,
}

/// Length of the music's fade at the end.
pub const MUSIC_FADE: f64 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    #[default]
    Bars,
    Fill,
    Blur,
}

impl Fit {
    pub const ALL: [Self; 3] = [Self::Bars, Self::Fill, Self::Blur];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Timeline {
    pub clips: Vec<EditClip>,
    pub texts: Vec<TextItem>,
    pub music: Option<Music>,
    pub aspect: Aspect,
    pub fit: Fit,
    pub quality: Quality,
}

/// What is saved between sessions.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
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

    /// The whole asset as a new clip at the end. `None` if it has no picture.
    pub fn append(&mut self, asset: Id) -> Option<Id> {
        let (has_video, duration) = self.asset(asset).map(|a| (a.has_video(), a.duration))?;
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
        self.timeline.clips.insert(index + 1, second);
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
        let mut copy = self.text(id)?.clone();
        copy.id = self.new_id();
        copy.y = (copy.y + 0.1).min(0.95);
        let id = copy.id;
        self.timeline.texts.push(copy);
        Some(id)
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

    pub fn add_text(&mut self, at: f64) -> Id {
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
            color: 0,
            style: TextStyle::Outline,
        });
        id
    }

    /// The exported frame size. Original never enlarges the first clip.
    pub fn canvas(&self) -> (u32, u32) {
        self.sized(self.timeline.quality.short_side(), false)
    }

    /// A small canvas of the same shape.
    pub fn preview_canvas(&self) -> (u32, u32) {
        self.sized(360, true)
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

    /// Drops clips and music whose file is no longer in the project.
    pub fn drop_orphans(&mut self) {
        let known: Vec<Id> = self.assets.iter().map(|a| a.id).collect();
        self.timeline.clips.retain(|c| known.contains(&c.asset));
        if self
            .timeline
            .music
            .as_ref()
            .is_some_and(|m| !known.contains(&m.asset))
        {
            self.timeline.music = None;
        }
    }

    /// Makes a file that may have been edited by hand safe to use.
    pub fn sanitize(&mut self) {
        let ok = |v: f64| v.is_finite() && v >= 0.0;
        self.assets
            .retain(|a| ok(a.duration) && a.duration >= MIN_LENGTH);
        self.drop_orphans();
        let durations: Vec<(Id, f64, bool)> = self
            .assets
            .iter()
            .map(|a| (a.id, a.duration, a.has_video()))
            .collect();
        let unit = |v: f64, (low, high): (f64, f64), default: f64| {
            if v.is_finite() {
                v.clamp(low, high)
            } else {
                default
            }
        };
        self.timeline.clips.retain_mut(|c| {
            let Some((_, duration, video)) = durations.iter().find(|(id, ..)| *id == c.asset)
            else {
                return false;
            };
            c.speed = unit(c.speed, SPEED, 1.0);
            c.volume = unit(c.volume, (0.0, MAX_VOLUME), 1.0);
            for value in [&mut c.brightness, &mut c.contrast, &mut c.saturation] {
                *value = unit(*value, (-1.0, 1.0), 0.0);
            }
            for value in [&mut c.fade_in, &mut c.fade_out] {
                *value = unit(*value, (0.0, MAX_FADE), 0.0);
            }
            c.end = c.end.min(*duration);
            *video && ok(c.start) && ok(c.end) && c.end - c.start >= 0.01
        });
        self.timeline.texts.retain_mut(|t| {
            t.x = unit(t.x, (0.0, 1.0), 0.5);
            t.y = unit(t.y, (0.0, 1.0), 0.8);
            t.size = unit(t.size, TEXT_SIZE, 0.09);
            t.text = clean_text(&t.text);
            ok(t.start) && ok(t.end) && t.end > t.start
        });
        if let Some(music) = &mut self.timeline.music {
            music.volume = unit(music.volume, (0.0, MAX_VOLUME), 1.0);
        }
        let used = self
            .assets
            .iter()
            .map(|a| a.id)
            .chain(self.timeline.clips.iter().map(|c| c.id))
            .chain(self.timeline.texts.iter().map(|t| t.id))
            .max()
            .unwrap_or(0);
        self.next_id = self.next_id.max(used);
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

    /// Start of each clip.
    pub fn starts(&self) -> Vec<f64> {
        self.clips
            .iter()
            .scan(0.0, |t, clip| {
                let start = *t;
                *t += clip.length();
                Some(start)
            })
            .collect()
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
        let mut order: Vec<usize> = (0..self.texts.len()).collect();
        order.sort_by(|a, b| self.texts[*a].start.total_cmp(&self.texts[*b].start));
        let mut rows = vec![0; self.texts.len()];
        let mut free_at: Vec<f64> = Vec::new();
        for i in order {
            let text = &self.texts[i];
            let row = match free_at.iter().position(|end| *end <= text.start + 1e-6) {
                Some(row) => row,
                None => {
                    free_at.push(0.0);
                    free_at.len() - 1
                }
            };
            free_at[row] = text.end;
            rows[i] = row;
        }
        rows
    }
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
pub fn texts_ass(texts: &[TextItem], (from, to): (f64, f64), (w, h): (u32, u32)) -> Option<String> {
    let short = f64::from(w.min(h));
    let mut events = String::new();
    for text in texts {
        let (start, end) = (text.start.max(from) - from, text.end.min(to) - from);
        let shown = clean(&text.text);
        if end - start < 0.01 || shown.is_empty() {
            continue;
        }
        let size = text.size * short;
        let style = match text.style {
            TextStyle::Outline => "Outline",
            TextStyle::Box => "Box",
            TextStyle::Plain => "Plain",
        };
        let border = match text.style {
            TextStyle::Outline => size * 0.06,
            TextStyle::Box => size * 0.16,
            TextStyle::Plain => 0.0,
        };
        events.push_str(&format!(
            "Dialogue: 0,{},{},{style},,0,0,0,,{{\\an5\\pos({:.1},{:.1})\\fs{:.1}\\bord{border:.1}\
             \\c{}\\3c{}}}{shown}\n",
            stamp(start),
            stamp(end),
            text.x * f64::from(w),
            text.y * f64::from(h),
            size,
            bgr(text.rgb()),
            bgr(text.back()),
        ));
    }
    if events.is_empty() {
        return None;
    }
    let margin = (f64::from(w) * 0.03) as u32;
    let style = |name: &str, border: u32| {
        format!(
            "Style: {name},Sans,48,&H00FFFFFF,&H00FFFFFF,&H00000000,&H00000000,-1,0,0,0,100,100,\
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
        assert_eq!(p.preview_canvas(), (360, 450));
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
        let id = p.add_text(4.0);
        p.timeline.texts[0].text = "{\\p1}hi\\N\nDialogue: x".into();
        assert_eq!(p.text(id).unwrap().end, 7.0);
        let doc = texts_ass(&p.timeline.texts, (5.0, 10.0), (1080, 1920)).unwrap();
        assert!(
            doc.contains("Dialogue: 0,0:00:00.00,0:00:02.00,Outline"),
            "{doc}"
        );
        assert!(doc.ends_with("}p1hiNDialogue: x\n"), "{doc}");
        assert_eq!(doc.matches("\nDialogue: ").count(), 1);
        assert!(doc.contains("\\pos(540.0,1536.0)"));
        assert_eq!(texts_ass(&p.timeline.texts, (7.0, 9.0), (1080, 1920)), None);
        p.timeline.texts[0].text = "  ".into();
        assert_eq!(texts_ass(&p.timeline.texts, (0.0, 9.0), (1080, 1920)), None);
    }

    #[test]
    fn overlapping_texts_get_their_own_rows() {
        let (mut p, ..) = project();
        p.add_text(0.0);
        p.add_text(1.0);
        p.add_text(3.0);
        assert_eq!(p.timeline.text_rows(), [0, 1, 0]);
        // Never past the last clip.
        p.add_text(15.0);
        assert_eq!(p.timeline.texts[3].end, 16.0);
    }

    #[test]
    fn saved_projects_are_made_safe() {
        let (mut p, ..) = project();
        p.add_text(0.0);
        p.next_id = 0;
        p.timeline.clips[0].speed = 0.0;
        p.timeline.clips[1].start = f64::NAN;
        p.timeline.texts[0].size = 9.0;
        p.timeline.music = Some(Music {
            asset: 99,
            volume: 1.0,
            fade_out: true,
        });
        p.sanitize();
        assert_eq!(p.timeline.clips.len(), 1);
        assert_eq!(p.timeline.clips[0].speed, SPEED.0);
        assert_eq!(p.timeline.texts[0].size, TEXT_SIZE.1);
        assert_eq!(p.timeline.music, None);
        let fresh = p.new_id();
        assert!(p.clip(fresh).is_none() && p.text(fresh).is_none());
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<EditProject>(&json).unwrap(), p);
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
}
