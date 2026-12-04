//! Streamer-oriented crop geometry.
//!
//! Coordinates are normalized to the source video frame so the UI can select
//! a webcam region without knowing the source resolution.

use serde::{Deserialize, Serialize};

use super::captions::{clean, FONT};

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

    /// Filter graph composing the face-cam above gameplay at 1080×1920.
    /// `names` is the escaped path of a folder holding [`NAMES_FILE`], made
    /// by [`names_ass`], and its font and nothing else: FFmpeg reads every
    /// file there. They are drawn over the sides of the webcam area, whose
    /// size is the same with and without them.
    pub fn filter(self, input: &str, output: &str, names: Option<&str>) -> String {
        let crop = Self::new(self.x, self.y, self.width, self.height);
        let names = names.map_or(String::new(), |dir| {
            format!(",ass=filename={dir}/{NAMES_FILE}:fontsdir={dir}")
        });
        // Video needs even edges. Odd ones move inwards, so no line of
        // gameplay shows beside the webcam.
        let low = |size, at: f32| format!("ceil({size}*{at}/2-0.01)*2");
        let high = |size, at: f32| format!("floor({size}*{at}/2+0.01)*2");
        format!(
            "[{input}]split=2[game-src][cam-src];\
             [game-src]scale=1080:1440:force_original_aspect_ratio=increase,crop=1080:1440,setsar=1[game];\
             [cam-src]crop={right}-{left}:{bottom}-{top}:{left}:{top},\
             scale=1080:480:force_original_aspect_ratio=decrease,\
             pad=1080:480:(ow-iw)/2:(oh-ih)/2:black,setsar=1{names}[cam];\
             [cam][game]vstack=inputs=2[{output}]",
            left = low("iw", crop.x),
            top = low("ih", crop.y),
            right = high("iw", crop.x + crop.width),
            bottom = high("ih", crop.y + crop.height),
        )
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

/// What a Studio export draws.
#[derive(Debug, Clone, PartialEq)]
pub struct StudioComposition {
    pub crop: StudioCrop,
    /// Empty draws no name.
    pub username: String,
}

impl From<StudioCrop> for StudioComposition {
    fn from(crop: StudioCrop) -> Self {
        Self {
            crop,
            username: String::new(),
        }
    }
}

const MAX_USERNAME_CHARS: usize = 30;

/// The name as it is saved, previewed and drawn.
pub fn clean_username(text: &str) -> String {
    clean(text)
        .chars()
        .take(MAX_USERNAME_CHARS)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// The document of [`names_ass`] in the folder given to [`StudioCrop::filter`].
pub const NAMES_FILE: &str = "names.ass";

/// ASS document for the 1080×480 webcam area: `username` up the left side and
/// the Cliptera logo and name down the right. `None` without a username.
pub fn names_ass(username: &str) -> Option<String> {
    let name = clean_username(username);
    if name.is_empty() {
        return None;
    }
    // Long names shrink to stay on one line inside the webcam area.
    let ems: f32 = name
        .chars()
        .map(|c| if c.is_ascii() { 0.62 } else { 1.0 })
        .sum();
    let size = (440.0 / ems).min(60.0) as u32;
    // assets/icon.svg, 64 units wide: the tile in one colour, the C with
    // play, and the clip cut out of the C. libass centres a drawing by its
    // size alone, so each starts at 0 0 and is placed by its centre; no
    // curve's control point lies outside its shape. The tile is centred at
    // 1024,150.
    const TILE: &str = "m 14 0 l 50 0 b 58 0 64 6 64 14 l 64 50 b 64 58 58 64 50 64 \
                        l 14 64 b 6 64 0 58 0 50 l 0 14 b 0 6 6 0 14 0";
    const C_AND_PLAY: &str = "m 28.38 4.37 b 25.25 1.56 21.2 0 17 0 b 7.61 0 0 7.61 0 17 \
                              b 0 26.39 7.61 34 17 34 b 21.2 34 25.25 32.44 28.38 29.63 \
                              l 24.03 24.8 b 22.1 26.54 19.59 27.5 17 27.5 \
                              b 11.2 27.5 6.5 22.8 6.5 17 b 6.5 11.2 11.2 6.5 17 6.5 \
                              b 19.59 6.5 22.1 7.46 24.03 9.2 \
                              m 23.81 16.2 l 15.19 11.22 b 14.26 10.68 13.8 10.95 13.8 12.02 \
                              l 13.8 21.98 b 13.8 23.05 14.26 23.32 15.19 22.78 l 23.81 17.8 \
                              b 24.74 17.27 24.74 16.73 23.81 16.2";
    const CLIP: &str = "m 5.63 17 b 7.12 14.42 7.91 11.48 7.91 8.5 b 7.91 5.52 7.12 2.58 5.63 0 \
                        l 0 3.25 b 0.92 4.85 1.41 6.66 1.41 8.5 b 1.41 10.34 0.92 12.15 0 13.75";
    // The outline keeps the text readable over a webcam that fills the width.
    let mut doc = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: 1080\nPlayResY: 480\nWrapStyle: 2\n\
         ScaledBorderAndShadow: yes\n\n\
         [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, \
         OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, \
         Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Name,{FONT},{size},&H00FFFFFF,&H00FFFFFF,&H00000000,&H00000000,-1,0,0,0,100,100,0,\
         0,1,3,0,5,0,0,0,-1\n\n\
         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
    );
    for text in [
        format!("{{\\pos(56,240)\\frz90}}{name}"),
        // #636ff6, between the two ends of the icon's gradient.
        format!("{{\\pos(1024,150)\\bord0\\c&HF66F63&\\p1}}{TILE}"),
        format!("{{\\pos(1019.09,150)\\bord0\\p1}}{C_AND_PLAY}"),
        // #fcd34d
        format!("{{\\pos(1039.15,147.4)\\bord0\\c&H4DD3FC&\\p1}}{CLIP}"),
        "{\\pos(1024,284)\\frz-90\\fs60}Cliptera".to_owned(),
    ] {
        doc.push_str(&format!(
            "Dialogue: 0,0:00:00.00,99:00:00.00,Name,,0,0,0,,{text}\n"
        ));
    }
    Some(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames_are_cleaned_and_cannot_inject_markup() {
        assert_eq!(clean_username("  @streamer \n"), "@streamer");
        assert_eq!(clean_username(&"x".repeat(80)).len(), 30);
        assert_eq!(names_ass(" {} "), None);
        let doc = names_ass("{\\an8}me\nDialogue: x").unwrap();
        assert!(doc.contains("\\frz90}an8meDialogue: x\n"), "{doc}");
        assert_eq!(doc.matches("\nDialogue: ").count(), 5);
    }

    #[test]
    fn names_never_change_the_webcam_size() {
        let crop = StudioCrop::default();
        let plain = crop.filter("0:v", "v", None);
        let named = crop.filter("0:v", "v", Some("/tmp/n"));
        assert_eq!(
            named.replace(",ass=filename=/tmp/n/names.ass:fontsdir=/tmp/n", ""),
            plain
        );
        assert_ne!(named, plain);
    }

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
}
