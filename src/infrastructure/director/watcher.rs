//! Watches the pictures of one camera: finds and follows the faces, notices
//! where the picture changes to another one, and tells for every face how
//! well its mouth goes with the sound.

use std::collections::{HashMap, VecDeque};

use ort::session::Session;
use ort::value::Tensor;

use super::lrasd::{FACE_SIDE, FEATURES, TONES, TONES_A_PICTURE};
use super::tones::{Tones, RATE, STEP};
use super::yunet;
use crate::domain::director::{Area, Clock, FaceTrack, Seen, Tracker};

/// Pictures a second, as many as the speaker model knows.
pub const RATE_SEEN: usize = 25;
/// Faces are looked for in every so many pictures; in between they are where
/// they must be.
const LOOK_EVERY: usize = 5;
/// The faces' pictures go through the model so many at a time, with those
/// around them that matter to it.
const AT_A_TIME: usize = 50;
const AROUND: usize = 9;
/// How many seconds are judged together; the mean of all counts, as short
/// looks are quick to notice a change and long ones are surer.
const JUDGED: [usize; 4] = [1, 2, 4, 6];
/// What a face's picture shows outside the camera's.
const NOTHING: f32 = 110.0;
/// A picture this different from the last is another shot, if the last ones
/// weren't all as different.
const CUT: f32 = 16.0;
const CUT_ABOVE_USUAL: f32 = 3.0;
const SMALL: (usize, usize) = (64, 36);

/// A picture: how bright each pixel is (0 to 255), then two planes of colour
/// for every second one.
#[derive(Clone)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl Picture {
    pub fn bytes(width: usize, height: usize) -> usize {
        width * height * 3 / 2
    }

    /// How bright it is at a place between pixels.
    fn bright(&self, x: f32, y: f32) -> f32 {
        if x < 0.0 || y < 0.0 || x > (self.width - 1) as f32 || y > (self.height - 1) as f32 {
            return NOTHING;
        }
        let (left, top) = (x as usize, y as usize);
        let (right, below) = (
            (left + 1).min(self.width - 1),
            (top + 1).min(self.height - 1),
        );
        let (x, y) = (x - left as f32, y - top as f32);
        let at = |x: usize, y: usize| f32::from(self.data[y * self.width + x]);
        let above = at(left, top) * (1.0 - x) + at(right, top) * x;
        let under = at(left, below) * (1.0 - x) + at(right, below) * x;
        above * (1.0 - y) + under * y
    }

    /// As the face model wants it: smaller, blue, green and red planes, and
    /// how much of them shows something.
    fn for_faces(&self) -> (Vec<f32>, (usize, usize)) {
        let side = yunet::SIDE;
        let scale = side as f32 / self.width.max(self.height) as f32;
        let shown = |size: usize| ((size as f32 * scale).round() as usize).min(side);
        let (width, height) = (shown(self.width), shown(self.height));
        let mut planes = vec![0f32; side * side * 3];
        let colour_at = self.width * self.height;
        let (wide, high) = (self.width / 2, self.height / 2);
        // Averages over what becomes one pixel, two by two places of it.
        let steps = [0.25f32, 0.75];
        for row in 0..height {
            for column in 0..width {
                let mut bright = 0.0;
                for dy in steps {
                    for dx in steps {
                        let x = (column as f32 + dx) / scale;
                        let y = (row as f32 + dy) / scale;
                        let x = (x as usize).min(self.width - 1);
                        let y = (y as usize).min(self.height - 1);
                        bright += f32::from(self.data[y * self.width + x]) / 4.0;
                    }
                }
                let x = ((column as f32 + 0.5) / scale / 2.0) as usize;
                let y = ((row as f32 + 0.5) / scale / 2.0) as usize;
                let at = colour_at + y.min(high - 1) * wide + x.min(wide - 1);
                let blue = f32::from(self.data[at]) - 128.0;
                let red = f32::from(self.data[at + wide * high]) - 128.0;
                let at = row * side + column;
                let colours = [
                    bright + 1.772 * blue,
                    bright - 0.344 * blue - 0.714 * red,
                    bright + 1.402 * red,
                ];
                for (plane, colour) in colours.into_iter().enumerate() {
                    planes[plane * side * side + at] = colour.clamp(0.0, 255.0);
                }
            }
        }
        (planes, (width, height))
    }

    fn small(&self) -> Vec<f32> {
        let (wide, high) = SMALL;
        let (across, down) = (self.width / wide, self.height / high);
        let mut small = Vec::with_capacity(wide * high);
        for row in 0..high {
            for column in 0..wide {
                let mut sum = 0u32;
                for y in (0..down).step_by(2) {
                    let from = (row * down + y) * self.width + column * across;
                    let pixels = self.data[from..from + across].iter().step_by(2);
                    sum += pixels.map(|p| u32::from(*p)).sum::<u32>();
                }
                let count = down.div_ceil(2) * across.div_ceil(2);
                small.push(sum as f32 / count as f32);
            }
        }
        small
    }

    /// The lower part of a face, as the speaker model was shown faces.
    fn mouth(&self, face: &Area, into: &mut Vec<u8>) {
        let (width, height) = (self.width as f32, self.height as f32);
        let size = (face.width * width).max(face.height * height);
        let (x, y) = face.center();
        let side = 0.7 * size;
        let (left, top) = (x * width - side / 2.0, y * height + 0.2 * size - side / 2.0);
        let step = side / FACE_SIDE as f32;
        for row in 0..FACE_SIDE {
            for column in 0..FACE_SIDE {
                let mut sum = 0.0;
                for dy in [0.25, 0.75] {
                    for dx in [0.25, 0.75] {
                        let x = left + (column as f32 + dx) * step - 0.5;
                        let y = top + (row as f32 + dy) * step - 0.5;
                        sum += self.bright(x, y);
                    }
                }
                into.push((sum / 4.0).round() as u8);
            }
        }
    }
}

/// The models it looks and listens with.
pub struct Models {
    pub faces: Session,
    pub face: Session,
    pub sound: Session,
    pub together: Session,
}

/// What a face did, so far.
#[derive(Default)]
struct Film {
    /// The number of its first picture, and how many there were.
    from: usize,
    count: usize,
    /// Pictures that weren't described yet, with [`AROUND`] before them that
    /// were, once there are any.
    pictures: Vec<u8>,
    described: usize,
    features: Vec<f32>,
}

/// The sound a camera's pictures go with: that of the project, which may be
/// another camera's, and when each picture was taken in it.
pub struct Sound<'a> {
    /// So many a second as [`RATE`].
    pub samples: &'a [i16],
    pub clock: Clock,
    /// When the first picture seen was taken, in the camera's time.
    pub first: f64,
}

pub struct Watcher<'a> {
    models: &'a mut Models,
    sound: Sound<'a>,
    tones: Tones,
    tracker: Tracker,
    /// The last pictures, up to when faces were last looked for.
    last: VecDeque<Picture>,
    count: usize,
    looked: Option<(usize, HashMap<u32, Area>)>,
    small: Vec<f32>,
    usual: f32,
    films: HashMap<u32, Film>,
    cuts: Vec<f64>,
    judged: HashMap<u32, (usize, Vec<f32>)>,
}

impl<'a> Watcher<'a> {
    pub fn new(models: &'a mut Models, sound: Sound<'a>) -> Self {
        Self {
            models,
            sound,
            tones: Tones::default(),
            tracker: Tracker::default(),
            last: VecDeque::new(),
            count: 0,
            looked: None,
            small: Vec::new(),
            usual: 0.0,
            films: HashMap::new(),
            cuts: Vec::new(),
            judged: HashMap::new(),
        }
    }

    /// The next picture, [`RATE_SEEN`] a second.
    pub fn see(&mut self, picture: Picture) -> ort::Result<()> {
        let small = picture.small();
        let off: f32 = small
            .iter()
            .zip(&self.small)
            .map(|(a, b)| (a - b).abs())
            .sum();
        let off = off / small.len() as f32;
        let cut = !self.small.is_empty() && off > CUT && off > self.usual * CUT_ABOVE_USUAL;
        self.usual = if cut {
            0.0
        } else {
            self.usual * 0.9 + off * 0.1
        };
        self.small = small;
        if cut {
            // Up to the last picture of the shot before.
            if self.count > 0 && self.looked.as_ref().is_some_and(|l| l.0 + 1 < self.count) {
                self.look(self.count - 1)?;
            }
            self.tracker.cut();
            self.end_films()?;
            self.looked = None;
            self.last.clear();
            self.cuts.push(self.count as f64 / RATE_SEEN as f64);
        }
        self.last.push_back(picture);
        self.count += 1;
        let due = self
            .looked
            .as_ref()
            .is_none_or(|l| self.count - 1 - l.0 >= LOOK_EVERY);
        if due {
            self.look(self.count - 1)?;
        }
        Ok(())
    }

    fn picture(&self, number: usize) -> Option<&Picture> {
        self.last
            .get((number + self.last.len()).checked_sub(self.count)?)
    }

    /// Looks for faces in a picture, and films those that were seen in the
    /// last one looked at as well.
    fn look(&mut self, number: usize) -> ort::Result<()> {
        let Some(picture) = self.picture(number) else {
            return Ok(());
        };
        let (planes, shown) = picture.for_faces();
        let faces = yunet::find(&mut self.models.faces, planes, shown)?;
        let numbers = self.tracker.see(number as f64 / RATE_SEEN as f64, &faces);
        let places: HashMap<u32, Area> = numbers
            .into_iter()
            .zip(faces.iter().map(|f| f.area))
            .collect();
        let before = self.looked.take();
        for (id, area) in &places {
            let known = before
                .as_ref()
                .and_then(|(at, places)| Some((*at, places.get(id)?)));
            let (first, from) = known.map_or((number, *area), |(at, from)| (at + 1, *from));
            let start = known.map_or(number, |(at, _)| at);
            let film = self.films.entry(*id).or_default();
            if film.count > 0 && film.from + film.count != first {
                // It was hidden for a moment: where it was is filmed, whatever
                // is there, so that the film stays as long as the sound.
                let (missing, size) = (first - film.from - film.count, FACE_SIDE * FACE_SIDE);
                film.pictures
                    .resize(film.pictures.len() + missing * size, NOTHING as u8);
                film.count += missing;
            }
            if film.count == 0 {
                film.from = first;
            }
            for at in first..=number {
                let share = match number == start {
                    true => 1.0,
                    false => (at - start) as f32 / (number - start) as f32,
                };
                let offset = (at + self.last.len()).checked_sub(self.count);
                if let Some(picture) = offset.and_then(|at| self.last.get(at)) {
                    picture.mouth(&from.towards(area, share), &mut film.pictures);
                    film.count += 1;
                }
            }
        }
        for id in places.keys() {
            let film = self.films.get_mut(id);
            if let Some(film) = film.filter(|f| f.count - f.described >= AT_A_TIME + AROUND) {
                describe(&mut self.models.face, film, false)?;
            }
        }
        self.looked = Some((number, places));
        while self.last.len() > 1 && self.count - self.last.len() < number {
            self.last.pop_front();
        }
        Ok(())
    }

    /// Judges every film there is: nobody in them is seen again.
    fn end_films(&mut self) -> ort::Result<()> {
        for (id, mut film) in std::mem::take(&mut self.films) {
            describe(&mut self.models.face, &mut film, true)?;
            let speaks = self.judge(&film)?;
            self.judged.insert(id, (film.from, speaks));
        }
        Ok(())
    }

    /// How likely a face speaks at each of its pictures.
    fn judge(&mut self, film: &Film) -> ort::Result<Vec<f32>> {
        let count = film.described;
        if count == 0 {
            return Ok(Vec::new());
        }
        let first = self.sound.first + film.from as f64 / RATE_SEEN as f64;
        let tones: Vec<f32> = (0..count * TONES_A_PICTURE)
            .flat_map(|at| {
                let camera = first + (at * STEP) as f64 / RATE as f64;
                let at = self.sound.clock.project(camera) * RATE as f64;
                match at >= 0.0 {
                    true => self.tones.at(self.sound.samples, at.round() as usize),
                    // Before the sound starts.
                    false => self.tones.at(&[], 0),
                }
            })
            .collect();
        let tones = Tensor::from_array(([count * TONES_A_PICTURE, TONES], tones))?;
        let heard = self.models.sound.run(ort::inputs!["tones" => tones])?;
        let heard = heard["sound_features"].try_extract_tensor::<f32>()?.1;
        let mut sums = vec![0f32; count];
        for seconds in JUDGED {
            let length = seconds * RATE_SEEN;
            for from in (0..count).step_by(length) {
                // Not a short rest by itself: it goes with those before it.
                let to = (from + length).min(count);
                let from = if to - from < RATE_SEEN {
                    to.saturating_sub(RATE_SEEN)
                } else {
                    from
                };
                let part = |values: &[f32]| {
                    let part = values[from * FEATURES..to * FEATURES].to_vec();
                    Tensor::from_array(([to - from, FEATURES], part))
                };
                let answer = self.models.together.run(ort::inputs![
                    "sound_features" => part(heard)?,
                    "face_features" => part(&film.features)?,
                ])?;
                let answer = answer["answer"].try_extract_tensor::<f32>()?.1;
                let fresh = from / length * length;
                for (at, pair) in (from..to).zip(answer.as_chunks::<2>().0) {
                    if at >= fresh || to == count && at >= count / length * length {
                        sums[at] += pair[1] - pair[0];
                    }
                }
            }
        }
        let each = JUDGED.len() as f32;
        Ok(sums
            .iter()
            .map(|sum| 1.0 / (1.0 + (-sum / each).exp()))
            .collect())
    }

    pub fn finish(mut self) -> ort::Result<Seen> {
        if self.count > 0 && self.looked.as_ref().is_some_and(|l| l.0 + 1 < self.count) {
            self.look(self.count - 1)?;
        }
        self.end_films()?;
        let first = self.sound.first;
        let judged = &mut self.judged;
        let faces = self.tracker.tracks().into_iter().filter_map(|track| {
            let (from, speaks) = judged.remove(&track.id)?;
            let around = |at: f64| {
                let at = ((at * RATE_SEEN as f64).round() as usize).saturating_sub(from);
                let to = (at + 3).min(speaks.len());
                let near = &speaks[at.saturating_sub(2).min(to)..to];
                near.iter().sum::<f32>() / near.len().max(1) as f32
            };
            let mut face = FaceTrack::new(&track, around);
            face.looks.iter_mut().for_each(|look| look.at += first);
            Some(face)
        });
        let faces = faces.collect();
        let cuts = self.cuts.iter().map(|cut| cut + first).collect();
        Ok(Seen { faces, cuts })
    }
}

/// Puts what the pictures of a film show into numbers. Until it has `ended`,
/// the last few wait for those after them.
fn describe(session: &mut Session, film: &mut Film, ended: bool) -> ort::Result<()> {
    const SIZE: usize = FACE_SIDE * FACE_SIDE;
    while film.count > film.described {
        let before = film.described.min(AROUND);
        let waiting = film.count - film.described;
        if !ended && waiting < AT_A_TIME + AROUND {
            break;
        }
        let new = waiting.min(AT_A_TIME);
        let shown = before + (new + AROUND).min(waiting);
        let faces = film.pictures[..shown * SIZE].iter().map(|p| f32::from(*p));
        let faces =
            Tensor::from_array(([shown, 1, FACE_SIDE, FACE_SIDE], faces.collect::<Vec<_>>()))?;
        let found = session.run(ort::inputs!["faces" => faces])?;
        let features = found["face_features"].try_extract_tensor::<f32>()?.1;
        film.features
            .extend_from_slice(&features[before * FEATURES..(before + new) * FEATURES]);
        film.described += new;
        let kept = film.described.min(AROUND);
        film.pictures.drain(..(before + new - kept) * SIZE);
    }
    Ok(())
}
