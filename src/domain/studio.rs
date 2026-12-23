//! The 9:16 composition: webcams cut out of the video, and the gameplay,
//! each a box placed anywhere on the vertical frame.
//!
//! Crops are fractions of the source frame, so the UI can select a webcam
//! without knowing the source resolution. Places are fractions of the
//! 1080×1920 frame.

use serde::{Deserialize, Serialize};

use super::media::Rational;

/// The frame every 9:16 clip is made at, in pixels.
pub const FRAME: (u32, u32) = (1080, 1920);
/// The most webcams one clip shows.
pub const MAX_CAMS: usize = 4;
/// The frame's width over its height.
const FRAME_ASPECT: f32 = 1080.0 / 1920.0;
/// The tallest the webcams get when laid out across the top, in pixels: a
/// quarter of the frame, as 9:16 clips have always had.
const TOP_ROW: f32 = 480.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioCrop {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Default for StudioCrop {
    fn default() -> Self {
        // A useful starting box for the common "webcam in the top-left"
        // streamer layout. The user can drag a new box over the preview.
        Self {
            x: 0.02,
            y: 0.02,
            width: 0.24,
            height: 0.30,
        }
    }
}

impl StudioCrop {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        let x = x.clamp(0.0, 0.98);
        let y = y.clamp(0.0, 0.98);
        let max_width = (1.0 - x).max(0.02);
        let max_height = (1.0 - y).max(0.02);
        let width = width.clamp(0.02, max_width);
        let height = height.clamp(0.02, max_height);
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// This part of a picture of `width` by `height`, as [`Self::crop_filter`]
    /// cuts it: left, top, width and height.
    pub fn pixels(self, width: u32, height: u32) -> (u32, u32, u32, u32) {
        let crop = Self::new(self.x, self.y, self.width, self.height);
        let low = |size: u32, at: f32| ((size as f32 * at / 2.0 - 0.01).ceil() as u32) * 2;
        let high = |size: u32, at: f32| ((size as f32 * at / 2.0 + 0.01).floor() as u32) * 2;
        let (left, top) = (low(width, crop.x), low(height, crop.y));
        (
            left,
            top,
            high(width, crop.x + crop.width).saturating_sub(left),
            high(height, crop.y + crop.height).saturating_sub(top),
        )
    }

    /// FFmpeg's crop of this part of the picture. Video needs even edges.
    /// Odd ones move inwards, so no line of gameplay shows beside the webcam.
    pub fn crop_filter(self) -> String {
        let crop = Self::new(self.x, self.y, self.width, self.height);
        let low = |size, at: f32| format!("ceil({size}*{at}/2-0.01)*2");
        let high = |size, at: f32| format!("floor({size}*{at}/2+0.01)*2");
        format!(
            "crop={right}-{left}:{bottom}-{top}:{left}:{top}",
            left = low("iw", crop.x),
            top = low("ih", crop.y),
            right = high("iw", crop.x + crop.width),
            bottom = high("ih", crop.y + crop.height),
        )
    }

    /// What a pointer at the point `at` of the picture takes hold of: a corner
    /// within `reach`, or the box.
    pub fn hit(self, at: (f32, f32), reach: (f32, f32)) -> Option<Handle> {
        let rect = self.rect();
        let inside = rect.contains(at).then_some(Handle::Move);
        rect.corner(at, reach).or(inside)
    }

    /// Moved, or resized by a corner, by (`dx`, `dy`) of the picture.
    pub fn dragged(self, handle: Handle, (dx, dy): (f32, f32)) -> Self {
        const SMALLEST: f32 = 0.02;
        if handle == Handle::Move {
            let x = (self.x + dx).clamp(0.0, 1.0 - self.width);
            let y = (self.y + dy).clamp(0.0, 1.0 - self.height);
            return Self::new(x, y, self.width, self.height);
        }
        let (sx, sy) = handle.sides();
        let (mut left, mut top) = (self.x, self.y);
        let (mut right, mut bottom) = (self.x + self.width, self.y + self.height);
        if sx < 0 {
            left = (left + dx).clamp(0.0, right - SMALLEST);
        } else {
            right = (right + dx).clamp(left + SMALLEST, 1.0);
        }
        if sy < 0 {
            top = (top + dy).clamp(0.0, bottom - SMALLEST);
        } else {
            bottom = (bottom + dy).clamp(top + SMALLEST, 1.0);
        }
        Self::new(left, top, right - left, bottom - top)
    }

    fn rect(self) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }
}

/// What a pointer takes hold of to change a box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    Move,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Handle {
    pub const CORNERS: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    /// The sides it moves, across and down: -1 the left or top, 1 the right
    /// or bottom, 0 for moving the whole box.
    fn sides(self) -> (i8, i8) {
        match self {
            Self::Move => (0, 0),
            Self::TopLeft => (-1, -1),
            Self::TopRight => (1, -1),
            Self::BottomLeft => (-1, 1),
            Self::BottomRight => (1, 1),
        }
    }
}

/// A box as fractions of what it lies on.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Rect {
    fn contains(self, (x, y): (f32, f32)) -> bool {
        x >= self.x && x <= self.x + self.width && y >= self.y && y <= self.y + self.height
    }

    /// The corner within `reach` of (x, y). Inside a small box a corner
    /// reaches a third of it at most, which leaves its middle to move it by.
    fn corner(self, (x, y): (f32, f32), (reach_x, reach_y): (f32, f32)) -> Option<Handle> {
        let near = |at: f32, from: f32, to: f32, side: i8, reach: f32| {
            let corner = if side < 0 { from } else { to };
            let inward = if side < 0 { at - corner } else { corner - at };
            inward >= -reach && inward <= reach.min((to - from) / 3.0)
        };
        Handle::CORNERS.into_iter().find(|handle| {
            let (sx, sy) = handle.sides();
            near(x, self.x, self.x + self.width, sx, reach_x)
                && near(y, self.y, self.y + self.height, sy, reach_y)
        })
    }
}

/// Sides of a crop moved onto a border by [`StudioCrop::snap`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SnappedEdges {
    pub left: bool,
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
}

impl SnappedEdges {
    pub fn describe(self) -> String {
        let missed: Vec<&str> = [
            (self.left, "left"),
            (self.top, "top"),
            (self.right, "right"),
            (self.bottom, "bottom"),
        ]
        .into_iter()
        .filter(|(found, _)| !found)
        .map(|(_, name)| name)
        .collect();
        match missed.len() {
            0 => "Snapped to the webcam's borders".into(),
            4 => "No clear border found nearby; adjust by hand".into(),
            _ => format!("No clear border: {}. Adjust by hand", missed.join(", ")),
        }
    }
}

impl StudioCrop {
    /// Moves each side onto the closest clear straight border in an RGBA
    /// frame. Sides without one stay where they are.
    pub fn snap(self, rgba: &[u8], width: usize, height: usize) -> (Self, SnappedEdges) {
        let mut found = SnappedEdges::default();
        if width < 16 || height < 16 || rgba.len() < width * height * 4 {
            return (self, found);
        }
        let luma = |x: usize, y: usize| {
            let p = &rgba[(y * width + x) * 4..][..3];
            (i32::from(p[0]) * 77 + i32::from(p[1]) * 150 + i32::from(p[2]) * 29) >> 8
        };
        let column = |x: usize, y: usize| luma(x, y);
        let row = |y: usize, x: usize| luma(x, y);
        let px = |v: f32, size: usize| ((v * size as f32).round() as usize).min(size);
        let (mut left, mut right) = (px(self.x, width), px(self.x + self.width, width));
        let (mut top, mut bottom) = (px(self.y, height), px(self.y + self.height, height));

        let (w, h) = (right.saturating_sub(left), bottom.saturating_sub(top));
        let rows = (top, bottom);
        if let Some(x) = border(&column, left, true, w, rows, width) {
            (left, found.left) = (x, true);
        }
        if let Some(x) = border(&column, right, false, w, rows, width) {
            (right, found.right) = (x, true);
        }
        let columns = (left, right);
        if let Some(y) = border(&row, top, true, h, columns, height) {
            (top, found.top) = (y, true);
        }
        if let Some(y) = border(&row, bottom, false, h, columns, height) {
            (bottom, found.bottom) = (y, true);
        }
        if right <= left + width / 50 || bottom <= top + height / 50 {
            return (self, SnappedEdges::default());
        }
        let crop = Self::new(
            left as f32 / width as f32,
            top as f32 / height as f32,
            (right - left) as f32 / width as f32,
            (bottom - top) as f32 / height as f32,
        );
        (crop, found)
    }
}

/// The line near `edge` where the picture changes along most of the box.
/// `at(line, i)` is a pixel's brightness, `first` the left or top side,
/// `length` the box's size across the line and `span` its extent along it.
fn border(
    at: &dyn Fn(usize, usize) -> i32,
    edge: usize,
    first: bool,
    length: usize,
    span: (usize, usize),
    size: usize,
) -> Option<usize> {
    const STEP: i32 = 16;
    // A thin frame has two steps; the inner one leaves the frame out.
    const FRAME: usize = 6;
    let reach = (length * 8 / 100).max(24);
    // Rounded corners and a loosely drawn box only affect the ends.
    let trim = span.1.saturating_sub(span.0) / 8;
    let (from, to) = (span.0 + trim, span.1 - trim);
    let (low, high) = (
        edge.saturating_sub(reach).max(1),
        (edge + reach).min(size - 1),
    );
    if to < from + 8 || low > high {
        return None;
    }
    // Share of the span with a step between this line and the previous one.
    let shares: Vec<f32> = (low..=high)
        .map(|line| {
            let steps = (from..to)
                .filter(|i| (at(line, *i) - at(line - 1, *i)).abs() >= STEP)
                .count();
            steps as f32 / (to - from) as f32
        })
        .collect();
    let mut sorted = shares.clone();
    sorted.sort_by(f32::total_cmp);
    // Busy gameplay has steps everywhere, so a border must stand out.
    let usual = sorted[sorted.len() / 2];
    let score = |i: usize| shares[i] * (1.0 - 0.3 * (low + i).abs_diff(edge) as f32 / reach as f32);
    let best = (0..shares.len())
        .filter(|i| shares[*i] >= 0.6 && shares[*i] >= usual + 0.3)
        .max_by(|a, b| score(*a).total_cmp(&score(*b)));
    let Some(best) = best else {
        // The webcam touches the side of the picture.
        let side = if first { 0 } else { size };
        return (side.abs_diff(edge) <= 4).then_some(side);
    };
    let inner = (1..=FRAME)
        .rev()
        .filter_map(|d| {
            if first {
                Some(best + d)
            } else {
                best.checked_sub(d)
            }
        })
        .find(|i| shares.get(*i).is_some_and(|s| *s >= 0.8 * shares[best]));
    Some(low + inner.unwrap_or(best))
}

/// A box on the 9:16 frame, as fractions of its width and height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Place {
    /// The whole frame.
    pub const FULL: Self = Self {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };
    /// The narrowest a box gets, as a share of the frame's width.
    pub const SMALLEST: f32 = 0.06;

    /// Kept whole inside the frame, and no smaller than [`Self::SMALLEST`]
    /// on either side.
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        let number = |v: f32, or: f32| if v.is_finite() { v } else { or };
        let width = number(width, 1.0).clamp(Self::SMALLEST, 1.0);
        let height = number(height, 1.0).clamp(Self::SMALLEST * FRAME_ASPECT, 1.0);
        Self {
            x: number(x, 0.0).clamp(0.0, 1.0 - width),
            y: number(y, 0.0).clamp(0.0, 1.0 - height),
            width,
            height,
        }
    }

    fn rect(self) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }

    /// In pixels of the frame, every edge even: x, y, width and height.
    pub fn pixels(self) -> (u32, u32, u32, u32) {
        let even =
            |v: f32, size: u32| (((v * size as f32) / 2.0).round().max(0.0) as u32 * 2).min(size);
        let (fw, fh) = FRAME;
        let (left, top) = (even(self.x, fw).min(fw - 2), even(self.y, fh).min(fh - 2));
        let right = even(self.x + self.width, fw).max(left + 2);
        let bottom = even(self.y + self.height, fh).max(top + 2);
        (left, top, right - left, bottom - top)
    }

    /// The same middle, `aspect` (width over height, in pixels) wide, as
    /// wide as it was unless that doesn't fit the frame.
    fn with_aspect(self, aspect: f32) -> Self {
        let (fw, fh) = (FRAME.0 as f32, FRAME.1 as f32);
        let (cx, cy) = (self.x + self.width / 2.0, self.y + self.height / 2.0);
        let mut width = self.width * fw;
        let mut height = width / aspect;
        if height > fh {
            height = fh;
            width = height * aspect;
        }
        Self::new(
            cx - width / fw / 2.0,
            cy - height / fh / 2.0,
            width / fw,
            height / fh,
        )
    }
}

/// A webcam: the part of the video it is, and where it goes on the frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cam {
    pub crop: StudioCrop,
    pub place: Place,
    /// Only the person is shown, without the room behind them.
    pub cut_out: bool,
}

/// A ready-made layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Arrangement {
    /// The webcams side by side across the top, the gameplay under them.
    #[default]
    Top,
    /// The gameplay fills the frame, the webcams small across its top. Those
    /// without their background stand at its bottom, large.
    Over,
}

impl Arrangement {
    pub const ALL: [Self; 2] = [Self::Top, Self::Over];
}

/// One box of the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioBox {
    Gameplay,
    Cam(usize),
}

/// A box being dragged on the frame: where it goes, and the lines it
/// snapped to, to show them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dragged {
    pub place: Place,
    /// A line down the frame, as a fraction of its width.
    pub guide_x: Option<f32>,
    /// A line across the frame, as a fraction of its height.
    pub guide_y: Option<f32>,
}

/// The shift that brings one of `points` onto one of `lines`, the smallest
/// within `reach`, and that line.
fn nearest(points: &[f32], lines: &[f32], reach: f32) -> (f32, Option<f32>) {
    let mut best: (f32, Option<f32>) = (0.0, None);
    for point in points {
        for line in lines {
            let shift = line - point;
            if shift.abs() <= reach && best.1.is_none_or(|_| shift.abs() < best.0.abs()) {
                best = (shift, Some(*line));
            }
        }
    }
    best
}

/// Every box of a 9:16 clip. Webcams keep their picture's shape on the
/// frame; the gameplay fills its box, cut at the sides or top as needed.
#[derive(Debug, Clone, PartialEq)]
pub struct StudioLayout {
    /// At least one; later ones are drawn over earlier ones.
    pub cams: Vec<Cam>,
    pub gameplay: Place,
    /// Width over height of the video the webcams are cut from.
    pub source_aspect: f32,
    /// The layout the boxes still follow, if none was moved by hand: adding
    /// or changing a webcam lays them out that way again.
    pub arrangement: Option<Arrangement>,
}

impl Default for StudioLayout {
    fn default() -> Self {
        let mut layout = Self {
            cams: vec![Cam {
                crop: StudioCrop::default(),
                place: Place::FULL,
                cut_out: false,
            }],
            gameplay: Place::FULL,
            source_aspect: 16.0 / 9.0,
            arrangement: None,
        };
        layout.arrange(Arrangement::Top);
        layout
    }
}

impl StudioLayout {
    /// Width over height of `crop` on the frame.
    pub fn aspect(&self, crop: StudioCrop) -> f32 {
        let aspect = crop.width * self.source_aspect / crop.height.max(0.001);
        if aspect.is_finite() {
            aspect.clamp(0.1, 10.0)
        } else {
            1.0
        }
    }

    /// Lays every box out anew, and keeps to it until one is moved.
    pub fn arrange(&mut self, arrangement: Arrangement) {
        let (fw, fh) = (FRAME.0 as f32, FRAME.1 as f32);
        let aspects: Vec<f32> = self.cams.iter().map(|cam| self.aspect(cam.crop)).collect();
        match arrangement {
            Arrangement::Top => {
                // One row as wide as the frame, no taller than a quarter.
                let row = (fw / aspects.iter().sum::<f32>()).min(TOP_ROW);
                let mut x = (fw - row * aspects.iter().sum::<f32>()) / 2.0;
                for (cam, aspect) in self.cams.iter_mut().zip(&aspects) {
                    let width = row * aspect;
                    cam.place = Place::new(x / fw, 0.0, width / fw, row / fh);
                    x += width;
                }
                self.gameplay = Place::new(0.0, row / fh, 1.0, 1.0 - row / fh);
            }
            Arrangement::Over => {
                let margin = 40.0;
                let standing = self.cams.iter().filter(|cam| cam.cut_out).count();
                let boxed = self.cams.len() - standing;
                let n = boxed.max(1) as f32;
                let width = ((fw - margin * (n + 1.0)) / n).min(fw * 0.42);
                // As wide as the others unless that makes it too tall.
                let boxed_width = |aspect: f32| width.min(fh * 0.3 * aspect);
                // A person is cut off where their webcam ends, so they stand
                // on the frame's edge, side by side.
                let share = fw / standing.max(1) as f32;
                let standing_width = |aspect: f32| share.min(fh * 0.4 * aspect);
                let row = |cut_out: bool, gap: f32, width: &dyn Fn(f32) -> f32| {
                    let widths = self.cams.iter().zip(&aspects);
                    let widths = widths.filter(|(cam, _)| cam.cut_out == cut_out);
                    let widths: Vec<f32> = widths.map(|(_, aspect)| width(*aspect)).collect();
                    let gaps = gap * (widths.len().max(1) - 1) as f32;
                    (fw - widths.iter().sum::<f32>() - gaps) / 2.0
                };
                let mut x = row(false, margin, &boxed_width);
                let mut standing_x = row(true, 0.0, &standing_width);
                for (cam, aspect) in self.cams.iter_mut().zip(&aspects) {
                    if cam.cut_out {
                        let width = standing_width(*aspect);
                        let height = width / aspect / fh;
                        cam.place = Place::new(standing_x / fw, 1.0 - height, width / fw, height);
                        standing_x += width;
                    } else {
                        let width = boxed_width(*aspect);
                        cam.place =
                            Place::new(x / fw, margin / fh, width / fw, width / aspect / fh);
                        x += width + margin;
                    }
                }
                self.gameplay = Place::FULL;
            }
        }
        self.arrangement = Some(arrangement);
    }

    /// After a webcam or the video changed: laid out again where the boxes
    /// follow a layout, otherwise each webcam keeps its middle and width.
    fn refit(&mut self) {
        match self.arrangement {
            Some(arrangement) => self.arrange(arrangement),
            None => {
                for i in 0..self.cams.len() {
                    let aspect = self.aspect(self.cams[i].crop);
                    self.cams[i].place = self.cams[i].place.with_aspect(aspect);
                }
            }
        }
    }

    /// The part of the video webcam `cam` shows.
    pub fn set_crop(&mut self, cam: usize, crop: StudioCrop) -> bool {
        let Some(slot) = self.cams.get_mut(cam) else {
            return false;
        };
        let crop = StudioCrop::new(crop.x, crop.y, crop.width, crop.height);
        if slot.crop == crop {
            return false;
        }
        slot.crop = crop;
        self.refit();
        true
    }

    /// A box moved or resized by hand. A webcam keeps its picture's shape.
    pub fn place(&mut self, which: StudioBox, place: Place) -> bool {
        let place = Place::new(place.x, place.y, place.width, place.height);
        let changed = match which {
            StudioBox::Gameplay => std::mem::replace(&mut self.gameplay, place) != place,
            StudioBox::Cam(i) => {
                let Some(crop) = self.cams.get(i).map(|cam| cam.crop) else {
                    return false;
                };
                let place = place.with_aspect(self.aspect(crop));
                std::mem::replace(&mut self.cams[i].place, place) != place
            }
        };
        if changed {
            self.arrangement = None;
        }
        changed
    }

    /// Takes the background away behind the person in webcam `cam`, or brings
    /// it back. Without it they belong on the gameplay, not on the black above
    /// it: boxes that still follow a layout are laid out that way.
    pub fn set_cut_out(&mut self, cam: usize, cut_out: bool) -> bool {
        let Some(slot) = self.cams.get_mut(cam) else {
            return false;
        };
        if std::mem::replace(&mut slot.cut_out, cut_out) == cut_out {
            return false;
        }
        if self.arrangement.is_some() {
            self.arrange(match cut_out {
                true => Arrangement::Over,
                false => self.arrangement.unwrap_or_default(),
            });
        }
        true
    }

    /// Whether any webcam is shown without its background.
    pub fn cuts_out(&self) -> bool {
        self.cams.iter().any(|cam| cam.cut_out)
    }

    /// Another webcam, beside the last one on the video: its number, or
    /// `None` when there are as many as a clip shows.
    pub fn add_cam(&mut self) -> Option<usize> {
        if self.cams.len() >= MAX_CAMS {
            return None;
        }
        let last = self
            .cams
            .last()
            .map_or(StudioCrop::default(), |cam| cam.crop);
        let crop = if last.x + 2.0 * last.width + 0.02 <= 1.0 {
            StudioCrop::new(last.x + last.width + 0.02, last.y, last.width, last.height)
        } else if last.y + 2.0 * last.height + 0.02 <= 1.0 {
            StudioCrop::new(last.x, last.y + last.height + 0.02, last.width, last.height)
        } else {
            StudioCrop::new(0.38, 0.35, last.width.min(0.24), last.height.min(0.3))
        };
        // In the middle of the frame, over everything, unless laid out.
        let place = Place::new(0.3, 0.42, 0.4, 0.16).with_aspect(self.aspect(crop));
        self.cams.push(Cam {
            crop,
            place,
            cut_out: false,
        });
        self.refit();
        Some(self.cams.len() - 1)
    }

    /// Takes a webcam away. The last one stays.
    pub fn remove_cam(&mut self, cam: usize) -> bool {
        if self.cams.len() <= 1 || cam >= self.cams.len() {
            return false;
        }
        self.cams.remove(cam);
        self.refit();
        true
    }

    /// The shape of the video the webcams are cut from.
    pub fn set_source_aspect(&mut self, aspect: f32) -> bool {
        if !aspect.is_finite() || aspect <= 0.0 || (aspect - self.source_aspect).abs() < 0.001 {
            return false;
        }
        self.source_aspect = aspect.clamp(0.1, 10.0);
        self.refit();
        true
    }

    /// Lines a box being moved snaps to: the frame's edges and middle, and
    /// the edges of every other box. Fractions of the frame's width and
    /// height.
    pub fn guides(&self, moving: StudioBox) -> (Vec<f32>, Vec<f32>) {
        let mut across = vec![0.0, 0.5, 1.0];
        let mut down = vec![0.0, 0.5, 1.0];
        let mut add = |place: Place| {
            across.extend([place.x, place.x + place.width]);
            down.extend([place.y, place.y + place.height]);
        };
        if moving != StudioBox::Gameplay {
            add(self.gameplay);
        }
        for (i, cam) in self.cams.iter().enumerate() {
            if moving != StudioBox::Cam(i) {
                add(cam.place);
            }
        }
        for lines in [&mut across, &mut down] {
            lines.sort_by(f32::total_cmp);
            lines.dedup_by(|a, b| (*a - *b).abs() < 0.001);
        }
        (across, down)
    }

    /// Where `which` is on the frame.
    pub fn place_of(&self, which: StudioBox) -> Option<Place> {
        match which {
            StudioBox::Gameplay => Some(self.gameplay),
            StudioBox::Cam(i) => self.cams.get(i).map(|cam| cam.place),
        }
    }

    /// What is under the point `at` of the frame: a corner of the box
    /// `selected` within `reach`, or else the topmost box there.
    pub fn hit(
        &self,
        at: (f32, f32),
        selected: Option<StudioBox>,
        reach: (f32, f32),
    ) -> Option<(StudioBox, Handle)> {
        let corner = selected.and_then(|which| {
            let place = self.place_of(which)?;
            Some((which, place.rect().corner(at, reach)?))
        });
        corner.or_else(|| {
            let cams = (0..self.cams.len()).rev().map(StudioBox::Cam);
            let mut boxes = cams.chain([StudioBox::Gameplay]);
            let which =
                boxes.find(|which| self.place_of(*which).is_some_and(|p| p.rect().contains(at)))?;
            Some((which, Handle::Move))
        })
    }

    /// Where `which`, at `from` when it was taken by `handle`, goes when the
    /// pointer has moved (`dx`, `dy`). Its edges and middle snap to the
    /// frame's and to the other boxes' edges within `reach`. A webcam keeps
    /// its picture's shape.
    pub fn drag(
        &self,
        which: StudioBox,
        handle: Handle,
        from: Place,
        (dx, dy): (f32, f32),
        reach: (f32, f32),
    ) -> Dragged {
        let (across, down) = self.guides(which);
        let from = Place::new(from.x, from.y, from.width, from.height);
        if handle == Handle::Move {
            let (width, height) = (from.width, from.height);
            let x = (from.x + dx).clamp(0.0, 1.0 - width);
            let y = (from.y + dy).clamp(0.0, 1.0 - height);
            let (shift_x, guide_x) = nearest(&[x, x + width / 2.0, x + width], &across, reach.0);
            let (shift_y, guide_y) = nearest(&[y, y + height / 2.0, y + height], &down, reach.1);
            return Dragged {
                place: Place::new(x + shift_x, y + shift_y, width, height),
                guide_x,
                guide_y,
            };
        }
        let (sx, sy) = handle.sides();
        let crop = match which {
            StudioBox::Cam(i) => self.cams.get(i).map(|cam| cam.crop),
            StudioBox::Gameplay => None,
        };
        let Some(crop) = crop else {
            return free_resize(from, (sx, sy), (dx, dy), (&across, &down), reach);
        };
        // Width over height, as fractions of the frame.
        let shape = self.aspect(crop) / FRAME_ASPECT;
        // The corner across stays where it is.
        let anchor_x = if sx < 0 { from.x + from.width } else { from.x };
        let anchor_y = if sy < 0 { from.y + from.height } else { from.y };
        let (sx, sy) = (f32::from(sx), f32::from(sy));
        // The width the pointer asks for, across or down: the larger.
        let by_x = (from.width + sx * dx).max(0.0);
        let by_y = (from.height + sy * dy).max(0.0) * shape;
        let room_x = if sx < 0.0 { anchor_x } else { 1.0 - anchor_x };
        let room_y = (if sy < 0.0 { anchor_y } else { 1.0 - anchor_y }) * shape;
        let room = room_x.min(room_y);
        let smallest = Place::SMALLEST
            .max(Place::SMALLEST * FRAME_ASPECT * shape)
            .min(room);
        let mut width = by_x.max(by_y).clamp(smallest, room);
        // The side that moves snaps, across or down, whichever is closer.
        let (shift_x, line_x) = nearest(&[anchor_x + sx * width], &across, reach.0);
        let (shift_y, line_y) = nearest(&[anchor_y + sy * width / shape], &down, reach.1);
        let snapped_x = (width + sx * shift_x).clamp(smallest, room);
        let snapped_y = (width + sy * shift_y * shape).clamp(smallest, room);
        let (mut guide_x, mut guide_y) = (None, None);
        match (line_x, line_y) {
            (Some(_), Some(_)) if shift_x.abs() / reach.0 <= shift_y.abs() / reach.1 => {
                (width, guide_x) = (snapped_x, line_x);
            }
            (Some(_), None) => (width, guide_x) = (snapped_x, line_x),
            (_, Some(_)) => (width, guide_y) = (snapped_y, line_y),
            (None, None) => {}
        }
        let height = width / shape;
        Dragged {
            place: Place::new(
                if sx < 0.0 { anchor_x - width } else { anchor_x },
                if sy < 0.0 {
                    anchor_y - height
                } else {
                    anchor_y
                },
                width,
                height,
            ),
            guide_x,
            guide_y,
        }
    }

    /// The webcam picked at the point `at` of the video: a corner of webcam
    /// `selected` within `reach`, or else the last webcam there.
    pub fn crop_hit(
        &self,
        at: (f32, f32),
        selected: usize,
        reach: (f32, f32),
    ) -> Option<(usize, Handle)> {
        let corner = self
            .cams
            .get(selected)
            .and_then(|cam| Some((selected, cam.crop.rect().corner(at, reach)?)));
        corner.or_else(|| {
            let cam = (0..self.cams.len())
                .rev()
                .find(|i| self.cams[*i].crop.rect().contains(at))?;
            Some((cam, Handle::Move))
        })
    }
}

/// A box of any shape resized by its corner `sides`; the sides that move
/// snap to `lines` within `reach`.
fn free_resize(
    from: Place,
    (sx, sy): (i8, i8),
    (dx, dy): (f32, f32),
    (across, down): (&[f32], &[f32]),
    reach: (f32, f32),
) -> Dragged {
    let smallest = (Place::SMALLEST, Place::SMALLEST * FRAME_ASPECT);
    let (mut left, mut top) = (from.x, from.y);
    let (mut right, mut bottom) = (from.x + from.width, from.y + from.height);
    let (guide_x, guide_y);
    if sx < 0 {
        let moved = (left + dx).clamp(0.0, right - smallest.0);
        let (shift, line) = nearest(&[moved], across, reach.0);
        (left, guide_x) = ((moved + shift).clamp(0.0, right - smallest.0), line);
    } else {
        let moved = (right + dx).clamp(left + smallest.0, 1.0);
        let (shift, line) = nearest(&[moved], across, reach.0);
        (right, guide_x) = ((moved + shift).clamp(left + smallest.0, 1.0), line);
    }
    if sy < 0 {
        let moved = (top + dy).clamp(0.0, bottom - smallest.1);
        let (shift, line) = nearest(&[moved], down, reach.1);
        (top, guide_y) = ((moved + shift).clamp(0.0, bottom - smallest.1), line);
    } else {
        let moved = (bottom + dy).clamp(top + smallest.1, 1.0);
        let (shift, line) = nearest(&[moved], down, reach.1);
        (bottom, guide_y) = ((moved + shift).clamp(top + smallest.1, 1.0), line);
    }
    Dragged {
        place: Place::new(left, top, right - left, bottom - top),
        guide_x,
        guide_y,
    }
}

/// The corners of the webcams on the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CamCorners {
    #[default]
    Sharp,
    Rounded,
}

impl CamCorners {
    pub const ALL: [Self; 2] = [Self::Sharp, Self::Rounded];

    /// The radius of a rounded webcam `width` by `height` pixels.
    pub fn radius(self, width: u32, height: u32) -> Option<u32> {
        match self {
            Self::Sharp => None,
            Self::Rounded => Some(rounding(width.min(height) as f32) as u32),
        }
    }
}

/// The radius of rounded corners on a box whose shorter side is `side`
/// pixels of the frame. The Vertical page draws its preview with it too.
pub fn rounding(side: f32) -> f32 {
    (side * 0.12).round().clamp(10.0, 56.0).min(side / 2.0)
}

/// What a 9:16 export draws.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StudioComposition {
    pub layout: StudioLayout,
    pub corners: CamCorners,
}

/// Videos that show, white on black, where the people in the webcams are.
#[derive(Debug, Clone, PartialEq)]
pub struct Masks {
    /// The steady frame rate they were made at: their first frame belongs to
    /// the clip's first, and so on.
    pub rate: Rational,
    /// FFmpeg's number of the input that holds each webcam's, where it has
    /// one.
    pub inputs: Vec<Option<usize>>,
}

/// Brings a video to `rate`, its first frame at its very start: the same
/// frames each time, wherever its own are.
pub fn steady(rate: Rational) -> String {
    format!("fps={}:start_time=0", rate.ratio())
}

impl StudioComposition {
    /// Filter graph turning `[input]` into the 1080×1920 `[output]`: the
    /// gameplay on black, the webcams over it in order.
    pub fn filter(&self, input: &str, output: &str) -> String {
        self.filter_with(input, output, None)
    }

    /// As [`Self::filter`]; webcams with a mask show only what is white in it.
    pub fn filter_with(&self, input: &str, output: &str, masks: Option<&Masks>) -> String {
        let (fw, fh) = FRAME;
        let cams = &self.layout.cams;
        let steady = masks.map_or_else(String::new, |masks| format!("{},", steady(masks.rate)));
        let mut graph = format!("[{input}]{steady}split={}[game-src]", cams.len() + 1);
        for i in 0..cams.len() {
            graph.push_str(&format!("[cam{i}-src]"));
        }
        let (x, y, w, h) = self.layout.gameplay.pixels();
        graph.push_str(&format!(
            ";[game-src]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},setsar=1"
        ));
        if (w, h) != (fw, fh) {
            graph.push_str(&format!(",pad={fw}:{fh}:{x}:{y}:black"));
        }
        let mut under = if cams.is_empty() {
            output.to_owned()
        } else {
            "layer0".to_owned()
        };
        graph.push_str(&format!("[{under}]"));
        for (i, cam) in cams.iter().enumerate() {
            let (x, y, w, h) = cam.place.pixels();
            graph.push_str(&format!(
                ";[cam{i}-src]{},scale={w}:{h}:force_original_aspect_ratio=increase,\
                 crop={w}:{h},setsar=1",
                cam.crop.crop_filter()
            ));
            let mask = masks.and_then(|masks| masks.inputs.get(i).copied().flatten());
            let cam_label = match (mask, self.corners.radius(w, h)) {
                // No corners: the person's own outline.
                (Some(mask), _) => {
                    graph.push_str(&format!(
                        ",format=yuva420p[cam{i}];\
                         [{mask}:v]settb={den}/{num},setpts=N,scale={w}:{h}:flags=bicubic,\
                         format=gray,setsar=1[mask{i}];\
                         [cam{i}][mask{i}]alphamerge",
                        // Files round their frames' times, which would show
                        // one's mask with the next.
                        num = masks.map_or(1, |masks| masks.rate.numerator),
                        den = masks.map_or(1, |masks| masks.rate.denominator),
                    ));
                    format!("cam{i}-person")
                }
                (None, None) => format!("cam{i}"),
                (None, Some(r)) => {
                    // A mask of one frame, repeated: transparent outside the
                    // rounded corners.
                    let inside = |at: &str, size: u32| {
                        format!("max(max({r}-{at}-0.5\\,{at}+0.5-{size}+{r})\\,0)")
                    };
                    graph.push_str(&format!(
                        ",format=yuva420p[cam{i}];\
                         color=c=white:s={w}x{h}:r=1:d=1,format=gray,\
                         geq=lum='255*clip({r}-hypot({}\\,{})+0.5\\,0\\,1)'[mask{i}];\
                         [cam{i}][mask{i}]alphamerge",
                        inside("X", w),
                        inside("Y", h),
                    ));
                    format!("cam{i}-round")
                }
            };
            graph.push_str(&format!("[{cam_label}]"));
            let next = if i + 1 == cams.len() {
                output.to_owned()
            } else {
                format!("layer{}", i + 1)
            };
            graph.push_str(&format!(";[{under}][{cam_label}]overlay={x}:{y}[{next}]"));
            under = next;
        }
        graph
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gameplay noise of the given strength with a webcam painted over it.
    fn frame(noise: u32, cam: Option<[usize; 4]>, frame: usize) -> Vec<u8> {
        let mut seed = 7u32;
        let mut out = Vec::with_capacity(640 * 360 * 4);
        for y in 0..360usize {
            for x in 0..640usize {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let mut v = 60 + (seed >> 16) % noise.max(1);
                if let Some([l, t, r, b]) = cam {
                    if (l..r).contains(&x) && (t..b).contains(&y) {
                        let inside = (l + frame..r - frame).contains(&x)
                            && (t + frame..b - frame).contains(&y);
                        // A gentle gradient inside, a white frame around it.
                        v = if inside { 150 + (x / 16) as u32 } else { 255 };
                        // Rounded corners.
                        let corner = x.abs_diff(l).min(x.abs_diff(r - 1))
                            + y.abs_diff(t).min(y.abs_diff(b - 1));
                        if corner < 8 {
                            v = 60;
                        }
                    }
                }
                out.extend([v as u8, v as u8, v as u8, 255]);
            }
        }
        out
    }

    fn snapped(rgba: &[u8], rough: [usize; 4]) -> ([usize; 4], SnappedEdges) {
        let [l, t, r, b] = rough;
        let crop = StudioCrop::new(
            l as f32 / 640.0,
            t as f32 / 360.0,
            (r - l) as f32 / 640.0,
            (b - t) as f32 / 360.0,
        );
        let (c, found) = crop.snap(rgba, 640, 360);
        let px = |v: f32, n: f32| (v * n).round() as usize;
        (
            [
                px(c.x, 640.0),
                px(c.y, 360.0),
                px(c.x + c.width, 640.0),
                px(c.y + c.height, 360.0),
            ],
            found,
        )
    }

    const ALL: SnappedEdges = SnappedEdges {
        left: true,
        top: true,
        right: true,
        bottom: true,
    };

    #[test]
    fn snap_finds_the_exact_border() {
        let cam = [100, 60, 300, 200];
        let rough = [88, 70, 311, 188];
        // Flat and busy gameplay, both without and with a thin frame.
        for noise in [1, 12, 60] {
            assert_eq!(
                snapped(&frame(noise, Some(cam), 0), rough),
                (cam, ALL),
                "{noise}"
            );
        }
        for thickness in [1, 3] {
            let [l, t, r, b] = cam;
            let inner = [l + thickness, t + thickness, r - thickness, b - thickness];
            assert_eq!(
                snapped(&frame(1, Some(cam), thickness), rough),
                (inner, ALL),
                "{thickness}"
            );
        }
    }

    #[test]
    fn snap_leaves_sides_without_a_border_alone() {
        let rough = [90, 70, 311, 190];
        for noise in [1, 60, 190] {
            let (edges, found) = snapped(&frame(noise, None, 0), rough);
            assert_eq!((edges, found), (rough, SnappedEdges::default()), "{noise}");
        }
        assert_eq!(found_note(SnappedEdges::default()), 4);
        assert_eq!(found_note(ALL), 0);
        // Bad input never panics.
        let crop = StudioCrop::default();
        assert_eq!(crop.snap(&[], 640, 360).0, crop);
    }

    fn found_note(found: SnappedEdges) -> usize {
        match found.describe() {
            note if note.starts_with("Snapped") => 0,
            note if note.contains("found nearby") => 4,
            _ => 1,
        }
    }

    #[test]
    fn snap_reaches_the_side_of_the_picture() {
        let cam = [0, 160, 200, 360];
        let (edges, found) = snapped(&frame(1, Some(cam), 0), [3, 150, 212, 358]);
        assert_eq!((edges, found), (cam, ALL));
    }

    #[test]
    fn crop_is_clamped_inside_the_source_frame() {
        let crop = StudioCrop::new(0.9, 0.95, 0.5, 0.5);
        assert_eq!(crop.x, 0.9);
        assert_eq!(crop.y, 0.95);
        assert!(crop.x + crop.width <= 1.0 + f32::EPSILON);
        assert!(crop.y + crop.height <= 1.0 + f32::EPSILON);
    }

    fn pixels(place: Place) -> (u32, u32, u32, u32) {
        place.pixels()
    }

    #[test]
    fn one_webcam_starts_as_9_16_clips_always_looked() {
        // The default box on a 16:9 video, fitted into the top quarter.
        let layout = StudioLayout::default();
        assert_eq!(layout.arrangement, Some(Arrangement::Top));
        // 480 × 0.24 × 16/9 / 0.3 = 683 wide, in the middle.
        assert_eq!(pixels(layout.cams[0].place), (198, 0, 684, 480));
        assert_eq!(pixels(layout.gameplay), (0, 480, 1080, 1440));
        let graph = StudioComposition::default().filter("0:v", "v");
        // 0.02 + 0.3 in f32 is 0.32000002: FFmpeg rounds it to even pixels.
        assert_eq!(
            graph,
            "[0:v]split=2[game-src][cam0-src];\
             [game-src]scale=1080:1440:force_original_aspect_ratio=increase,crop=1080:1440,\
             setsar=1,pad=1080:1920:0:480:black[layer0];\
             [cam0-src]crop=floor(iw*0.26/2+0.01)*2-ceil(iw*0.02/2-0.01)*2:\
             floor(ih*0.32000002/2+0.01)*2-ceil(ih*0.02/2-0.01)*2:ceil(iw*0.02/2-0.01)*2:\
             ceil(ih*0.02/2-0.01)*2,scale=684:480:force_original_aspect_ratio=increase,\
             crop=684:480,setsar=1[cam0];[layer0][cam0]overlay=198:0[v]"
        );
    }

    #[test]
    fn webcams_across_the_top_fill_its_width_and_keep_their_shape() {
        let mut layout = StudioLayout::default();
        assert_eq!(layout.add_cam(), Some(1));
        // Two 4:3 webcams: 540 wide each, 405 high, the gameplay under them.
        for cam in 0..2 {
            layout.set_crop(cam, StudioCrop::new(0.1 * cam as f32, 0.0, 0.3, 0.4));
        }
        assert_eq!(pixels(layout.cams[0].place), (0, 0, 540, 406));
        assert_eq!(pixels(layout.cams[1].place), (540, 0, 540, 406));
        assert_eq!(pixels(layout.gameplay), (0, 406, 1080, 1514));
        // Four at most.
        assert!(layout.add_cam().is_some() && layout.add_cam().is_some());
        assert_eq!(layout.add_cam(), None);
        assert_eq!(layout.cams.len(), MAX_CAMS);
        // The last one stays.
        while layout.remove_cam(0) {}
        assert_eq!(layout.cams.len(), 1);
        assert!(!layout.remove_cam(0));
    }

    #[test]
    fn over_the_gameplay_the_webcams_are_small_across_its_top() {
        let mut layout = StudioLayout::default();
        layout.add_cam();
        layout.arrange(Arrangement::Over);
        assert_eq!(layout.gameplay, Place::FULL);
        let (a, b) = (pixels(layout.cams[0].place), pixels(layout.cams[1].place));
        assert_eq!((a.1, b.1), (40, 40));
        assert!(a.0 + a.2 + 40 <= b.0 + 1, "{a:?} {b:?}");
        assert_eq!(a.0, 1080 - (b.0 + b.2), "centred");
    }

    #[test]
    fn a_box_moved_by_hand_stays_where_it_was_put() {
        let mut layout = StudioLayout::default();
        let aspect = layout.aspect(layout.cams[0].crop);
        // Dragged into the middle and made wider: still the webcam's shape.
        assert!(layout.place(StudioBox::Cam(0), Place::new(0.2, 0.3, 0.6, 0.1)));
        assert_eq!(layout.arrangement, None);
        let place = layout.cams[0].place;
        let shown = place.width * 1080.0 / (place.height * 1920.0);
        assert!((shown - aspect).abs() < 0.01, "{shown} {aspect}");
        assert!((place.x + place.width / 2.0 - 0.5).abs() < 0.001);
        // A new crop keeps its middle and width, not the layout.
        layout.set_crop(0, StudioCrop::new(0.0, 0.0, 0.2, 0.4));
        let moved = layout.cams[0].place;
        assert!((moved.width - place.width).abs() < 0.001);
        assert!((moved.y + moved.height / 2.0 - (place.y + place.height / 2.0)).abs() < 0.001);
        // The gameplay takes any shape, inside the frame.
        layout.place(StudioBox::Gameplay, Place::new(0.5, 0.5, 0.8, 0.8));
        assert_eq!(layout.gameplay, Place::new(0.2, 0.2, 0.8, 0.8));
        assert!(!layout.place(StudioBox::Cam(7), Place::FULL));
    }

    #[test]
    fn boxes_never_leave_the_frame_and_have_even_edges() {
        for place in [
            Place::new(-1.0, 2.0, 5.0, 0.0),
            Place::new(0.97, 0.99, 0.333, 0.177),
            Place::new(f32::NAN, 0.5, f32::INFINITY, 0.3),
        ] {
            let (x, y, w, h) = place.pixels();
            assert!(x + w <= 1080 && y + h <= 1920, "{place:?}");
            assert!([x, y, w, h].iter().all(|v| v % 2 == 0), "{place:?}");
            assert!(w >= 64 && h >= 64, "{place:?}");
        }
    }

    #[test]
    fn a_new_video_shape_refits_the_webcams() {
        let mut layout = StudioLayout::default();
        assert!(!layout.set_source_aspect(16.0 / 9.0));
        assert!(layout.set_source_aspect(4.0 / 3.0));
        // Narrower now, so shorter on the 480 row: still the full row high.
        let (_, _, w, h) = pixels(layout.cams[0].place);
        assert_eq!(h, 480);
        assert!((w as f32 / h as f32 - layout.aspect(layout.cams[0].crop)).abs() < 0.01);
        assert!(!layout.set_source_aspect(f32::NAN));
    }

    #[test]
    fn a_moving_box_snaps_to_the_frame_and_the_others_not_itself() {
        let layout = StudioLayout::default();
        let (across, down) = layout.guides(StudioBox::Cam(0));
        assert_eq!(across, [0.0, 0.5, 1.0]);
        assert!(down.contains(&0.25), "the gameplay's top: {down:?}");
        let (across, _) = layout.guides(StudioBox::Gameplay);
        let left = layout.cams[0].place.x;
        assert!(across.contains(&left), "the webcam's left: {across:?}");
    }

    #[test]
    fn people_without_their_background_stand_on_the_gameplay() {
        let mut layout = StudioLayout::default();
        layout.add_cam();
        assert!(!layout.cuts_out());
        assert!(layout.set_cut_out(0, true));
        assert!(!layout.set_cut_out(0, true), "already so");
        assert!(!layout.set_cut_out(9, true));
        assert!(layout.cuts_out());
        assert_eq!(layout.arrangement, Some(Arrangement::Over));
        assert_eq!(layout.gameplay, Place::FULL);
        let (person, boxed) = (layout.cams[0].place, layout.cams[1].place);
        assert!((person.y + person.height - 1.0).abs() < 1e-4, "{person:?}");
        assert!((person.x + person.width / 2.0 - 0.5).abs() < 1e-3);
        assert!(boxed.y < 0.05, "{boxed:?}");
        assert!((boxed.x + boxed.width / 2.0 - 0.5).abs() < 1e-3);
        assert!(person.width > boxed.width);

        // Two of them, side by side.
        layout.set_cut_out(1, true);
        let (a, b) = (layout.cams[0].place, layout.cams[1].place);
        assert!(a.x + a.width <= b.x + 1e-3, "{a:?} {b:?}");
        assert!(b.x + b.width <= 1.0 + 1e-3);

        // A box put somewhere by hand stays there.
        layout.place(StudioBox::Cam(0), Place::new(0.1, 0.1, 0.3, 0.1));
        let put = layout.cams[0].place;
        layout.set_cut_out(0, false);
        assert_eq!(layout.cams[0].place, put);
    }

    #[test]
    fn a_webcam_in_pixels_is_what_is_cut_out() {
        let crop = StudioCrop::new(0.25, 0.5, 0.25, 0.25);
        assert_eq!(crop.pixels(1920, 1080), (480, 540, 480, 270));
        // Odd edges move inwards.
        let odd = StudioCrop::new(3.0 / 100.0, 0.0, 10.0 / 100.0, 1.0);
        assert_eq!(odd.pixels(100, 50), (4, 0, 8, 50));
    }

    #[test]
    fn a_masked_webcam_shows_only_the_person() {
        let mut composition = StudioComposition {
            corners: CamCorners::Rounded,
            ..StudioComposition::default()
        };
        composition.layout.add_cam();
        let masks = Masks {
            rate: Rational::new(60, 1).unwrap(),
            inputs: vec![Some(1), None],
        };
        let graph = composition.filter_with("0:v", "v", Some(&masks));
        assert!(
            graph.starts_with("[0:v]fps=60/1:start_time=0,split=3"),
            "{graph}"
        );
        assert_eq!(graph.matches("[1:v]").count(), 1, "{graph}");
        assert!(graph.contains("[cam0-person]overlay"), "{graph}");
        assert!(graph.contains("[cam1-round]overlay"), "{graph}");
        assert_eq!(graph.matches("geq").count(), 1, "{graph}");
    }

    #[test]
    fn rounded_webcams_are_masked_and_sharp_ones_are_not() {
        let mut composition = StudioComposition::default();
        assert!(!composition.filter("0:v", "v").contains("alphamerge"));
        composition.corners = CamCorners::Rounded;
        composition.layout.add_cam();
        let graph = composition.filter("0:v", "v");
        assert_eq!(graph.matches("alphamerge").count(), 2, "{graph}");
        // Two webcams of the default shape share the width: 540 × 380.
        assert!(
            graph.contains("color=c=white:s=540x380:r=1:d=1,format=gray"),
            "{graph}"
        );
        assert!(graph.contains("geq=lum='255*clip(46-hypot("), "{graph}");
        assert!(
            graph.ends_with("[layer1][cam1-round]overlay=540:0[v]"),
            "{graph}"
        );
        assert_eq!(CamCorners::Rounded.radius(682, 480), Some(56));
        assert_eq!(CamCorners::Rounded.radius(200, 120), Some(14));
        assert_eq!(CamCorners::Sharp.radius(682, 480), None);
    }
}
