//! The streamers found in parts of a video, shown without their background
//! while it plays: Vertical's webcams and Edit's parts.

use std::sync::Arc;
use std::time::{Duration, Instant};

use slint::Image;

use crate::app::state::CutoutState;
use crate::domain::cutout::{edge, Grey, Motion, FITS, FITS_WELL};
use crate::domain::StudioCrop;
use crate::services::cutout::Picture;
use crate::services::playback::VideoFrame;

/// How often they are looked for while a video plays: it takes about a tenth
/// of a second of one core each time.
pub(super) const LOOK_EVERY: Duration = Duration::from_millis(500);
/// And while they move so much that the last shape hardly fits.
const LOOK_AGAIN: Duration = Duration::from_millis(150);

/// The streamers last found in webcams shown without their background. While
/// a video plays its pictures are seen through the shapes found last:
/// looking for a shape takes too long for every picture.
#[derive(Default)]
pub(super) struct People {
    count: u64,
    found: Vec<Found>,
    /// When the player's last picture came.
    came: Option<Instant>,
    /// Its next one is to be looked at.
    pub(super) wanted: bool,
    /// When one was last.
    looked: Option<Instant>,
    pub(super) newest: Option<Picture>,
}

struct Found {
    crop: StudioCrop,
    person: Picture,
    /// Them in it, small, to see how they moved since.
    grey: Grey,
    inside: Vec<bool>,
    motion: Motion,
    /// The shape doesn't fit the player's picture: they turned round, say.
    lost: bool,
    /// Or it soon won't.
    worn: bool,
    shown: Image,
}

impl Found {
    fn new(crop: StudioCrop, person: Picture, shown: Option<Image>) -> Self {
        let (width, height) = (person.width as usize, person.height as usize);
        let grey = Grey::of::<4>(&person.rgba, 0, width * 4, (width, height));
        let inside = grey.inside(|x, y| {
            let (x, y) = ((x * width as f32) as usize, (y * height as f32) as usize);
            let alpha = person.rgba.get((y * width + x) * 4 + 3);
            alpha.is_some_and(|alpha| *alpha > 200)
        });
        let shown = shown.unwrap_or_else(|| {
            let mut rgba = person.rgba.to_vec();
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel[3] = opaque(f32::from(pixel[3]));
            }
            image(&rgba, person.width, person.height)
        });
        Self {
            crop,
            person,
            grey,
            inside,
            motion: Motion::default(),
            lost: false,
            worn: false,
            shown,
        }
    }

    /// Their part of a frame, through their shape, moved as they did since it
    /// was found. `None` where it doesn't fit: what was shown last is better
    /// than pieces of the game.
    fn through(&mut self, frame: &VideoFrame) -> Option<Image> {
        let (left, top, width, height) = self.crop.pixels(frame.width, frame.height);
        let (across, down) = (self.person.width as usize, self.person.height as usize);
        if width == 0 || height == 0 || across < 2 || down < 2 {
            return None;
        }
        let (w, h) = (width as usize, height as usize);
        let row = frame.width as usize * 4;
        let start = top as usize * row + left as usize * 4;
        let now = Grey::of::<4>(&frame.rgba, start, row, (w, h));
        let (motion, off) = Motion::between(&self.grey, &now, &self.inside, self.motion);
        self.lost = off > FITS;
        self.worn = off > FITS_WELL;
        if self.lost {
            return None;
        }
        self.motion = motion;
        let alpha = |x: usize, y: usize| {
            let at = (y.min(down - 1) * across + x.min(across - 1)) * 4 + 3;
            self.person.rgba.get(at).copied().map_or(0.0, f32::from)
        };
        // From the frame's pixels to those the shape was found in.
        let (wide, high) = (across as f32 / w as f32, down as f32 / h as f32);
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            let line = frame.rgba.get(start + y * row..start + y * row + w * 4)?;
            for (x, pixel) in line.as_chunks::<4>().0.iter().enumerate() {
                let (u, v) = self.motion.before(x as f32, y as f32, w as f32, h as f32);
                // What came in from beyond the webcam's sides goes on as at
                // them.
                let u = ((u + 0.5) * wide - 0.5).clamp(0.0, (across - 1) as f32);
                let v = ((v + 0.5) * high - 0.5).clamp(0.0, (down - 1) as f32);
                let (i, j) = (u as usize, v as usize);
                let (right, below) = (u - i as f32, v - j as f32);
                let upper = alpha(i, j) + (alpha(i + 1, j) - alpha(i, j)) * right;
                let lower = alpha(i, j + 1) + (alpha(i + 1, j + 1) - alpha(i, j + 1)) * right;
                let level = opaque(upper + (lower - upper) * below);
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], level]);
            }
        }
        Some(image(&rgba, width, height))
    }
}

/// `alpha`: the model's, up to 255.
fn opaque(alpha: f32) -> u8 {
    (edge(alpha / 255.0) * 255.0).round() as u8
}

/// Pictures come at least this often while a video plays.
const FLOWING: Duration = Duration::from_millis(250);

impl People {
    pub(super) fn flowing(&self) -> bool {
        self.came.is_some_and(|came| came.elapsed() < FLOWING)
    }

    pub(super) fn take(&mut self, cutout: &CutoutState) {
        if self.count == cutout.stills_count {
            return;
        }
        self.count = cutout.stills_count;
        let flowing = self.flowing();
        let mut before = std::mem::take(&mut self.found);
        for still in &cutout.stills {
            let Some(person) = still.person.clone() else {
                continue;
            };
            let known = before.iter().position(|found| found.crop == still.crop);
            let before = known.map(|at| before.swap_remove(at));
            // While a video plays the next picture is seen through the new
            // shape, unless what is shown is of a while ago.
            let shown = before
                .filter(|found| flowing && !found.lost)
                .map(|found| found.shown);
            self.found.push(Found::new(still.crop, person, shown));
        }
    }

    /// Who was found in exactly that part of the video.
    pub(super) fn within(&self, crop: StudioCrop) -> Option<Image> {
        let found = self.found.iter().find(|found| found.crop == crop);
        found.map(|found| found.shown.clone())
    }

    /// The player's next picture, before it is shown: `show` has the part and
    /// the streamer in it, as they are in that picture.
    pub(super) fn came(&mut self, frame: &VideoFrame, mut show: impl FnMut(StudioCrop, &Image)) {
        self.came = Some(Instant::now());
        for found in &mut self.found {
            if let Some(shown) = found.through(frame) {
                found.shown = shown;
                show(found.crop, &found.shown);
            }
        }
        let worn = self.found.iter().any(|found| found.worn)
            && self.looked.is_none_or(|at| at.elapsed() >= LOOK_AGAIN);
        if std::mem::take(&mut self.wanted) || worn {
            self.looked = Some(Instant::now());
            self.newest = Some(picture(frame));
        }
    }
}

/// A frame, to be looked at.
pub(super) fn picture(frame: &VideoFrame) -> Picture {
    Picture {
        width: frame.width,
        height: frame.height,
        rgba: Arc::new(frame.rgba.clone()),
    }
}

fn image(rgba: &[u8], width: u32, height: u32) -> Image {
    let pixels =
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(rgba, width, height);
    Image::from_rgba8(pixels)
}
