//! What part of a camera's picture a shot shows, and how it moves. The size
//! stays the same for a whole shot; the place waits until someone has really
//! moved and then glides after them, as a person with a camera would.

use serde::{Deserialize, Serialize};

use super::cast::{goes_on, Cast, Clock, FaceTrack, Look, Seen, UNSURE};
use super::face::Area;
use super::settings::{DirectorSettings, Shape};

/// From `at` on the picture glides to `area`, for `glide` seconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Key {
    /// Seconds of the project.
    pub at: f64,
    pub area: Area,
    pub glide: f64,
}

/// Quick in the middle, slow at both ends.
pub fn eased(share: f64) -> f64 {
    let share = share.clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// What is shown at a moment.
pub fn area_at(keys: &[Key], at: f64) -> Area {
    let mut area = keys.first().map_or(WHOLE, |k| k.area);
    for key in keys.iter().take_while(|k| k.at <= at) {
        let share = match key.glide > 0.0 {
            true => eased((at - key.at) / key.glide),
            false => 1.0,
        };
        area = area.towards(&key.area, share as f32);
    }
    area
}

pub const WHOLE: Area = Area {
    x: 0.0,
    y: 0.0,
    width: 1.0,
    height: 1.0,
};

/// A part of the video that is made, and what it shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    /// Where in the video.
    pub place: Area,
    pub keys: Vec<Key>,
}

/// The whole picture of a shot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Composed {
    /// What the panes leave free shows the camera's picture, blurred.
    pub blurred: bool,
    pub panes: Vec<Pane>,
}

/// Who or what a shot shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    /// The person with this number.
    One(u32),
    Group(Vec<u32>),
    Whole,
}

impl View {
    pub fn people(&self) -> &[u32] {
        match self {
            Self::One(person) => std::slice::from_ref(person),
            Self::Group(people) => people,
            Self::Whole => &[],
        }
    }
}

/// A camera whose picture is cut to size.
pub struct Scene<'a> {
    pub seen: &'a Seen,
    pub clock: Clock,
    /// Which of the cameras it is.
    pub camera: usize,
    /// Its picture, in pixels.
    pub size: (u32, u32),
    pub cast: &'a Cast,
}

impl Scene<'_> {
    /// Someone's tracks, and how sure each is theirs.
    fn tracks(&self, person: u32) -> impl Iterator<Item = (&FaceTrack, f32)> {
        let tracks = self.cast.tracks(person, self.camera);
        tracks.filter_map(|(track, sure)| Some((self.seen.faces.get(track)?, sure)))
    }

    /// A person's face at a moment of the project. Lost for a while and found
    /// again where it was, as after looking down, it was there all along.
    pub fn look(&self, person: u32, at: f64) -> Option<Look> {
        self.known(person, at).map(|(look, _)| look)
    }

    /// The face, and how sure it is that it is this person's.
    pub fn known(&self, person: u32, at: f64) -> Option<(Look, f32)> {
        let at = self.clock.camera(at);
        self.tracks(person)
            .filter_map(|(track, sure)| Some((track.at(at)?, sure)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .or_else(|| self.hidden(person, at))
    }

    fn hidden(&self, person: u32, at: f64) -> Option<(Look, f32)> {
        type Known = Option<(Look, f32)>;
        let (mut before, mut after): (Known, Known) = (None, None);
        for (track, sure) in self.tracks(person) {
            match (track.looks.first(), track.looks.last()) {
                (_, Some(last)) if last.at < at => {
                    before = before.filter(|b| b.0.at >= last.at).or(Some((*last, sure)));
                }
                (Some(first), _) if first.at > at => {
                    after = after
                        .filter(|a| a.0.at <= first.at)
                        .or(Some((*first, sure)));
                }
                _ => {}
            }
        }
        let ((before, sure), (after, other)) = before.zip(after)?;
        let cut = |cut: &f64| *cut > before.at && *cut <= after.at;
        let same = after.at - before.at <= HIDDEN && !self.seen.cuts.iter().any(cut);
        goes_on(&before.area, &after.area).filter(|_| same)?;
        let share = ((at - before.at) / (after.at - before.at)) as f32;
        let look = Look {
            at,
            area: before.area.towards(&after.area, share),
            sure: before.sure.min(after.sure) * 0.5,
            frontal: before.frontal.min(after.frontal) * 0.5,
            speaks: 0.0,
        };
        Some((look, sure.min(other)))
    }

    /// Their face from moment to moment, in the project's time. Faces that
    /// are only possibly theirs count where no other is seen.
    fn looks(&self, person: u32, (start, end): (f64, f64)) -> Vec<(f64, Area)> {
        let (from, to) = (self.clock.camera(start), self.clock.camera(end));
        let within = |look: &&Look| look.at >= from - 1e-6 && look.at <= to + 1e-6;
        let mut tracks: Vec<(&FaceTrack, f32)> = self
            .tracks(person)
            .filter(|(track, _)| track.looks.iter().any(|look| within(&look)))
            .collect();
        if tracks.iter().any(|(_, sure)| *sure >= UNSURE) {
            tracks.retain(|(_, sure)| *sure >= UNSURE);
        }
        let looks = tracks.iter().flat_map(|(track, _)| &track.looks);
        let looks = looks.filter(within);
        let mut looks: Vec<(f64, Area)> = looks
            .map(|look| (self.clock.project(look.at), look.area))
            .collect();
        looks.sort_by(|a, b| a.0.total_cmp(&b.0));
        looks
    }

    fn ratio(&self) -> f32 {
        self.size.0.max(1) as f32 / self.size.1.max(1) as f32
    }
}

/// A face not seen for longer than this may have been gone.
const HIDDEN: f64 = 15.0;
/// Where the middle of a face is in a picture of one person, from its top.
const EYES: f32 = 0.40;
/// Free space over a face's box for the hair, in heights of the face.
const HAIR: f32 = 0.45;
/// And under it, for the chin and shoulders.
const CHIN: f32 = 0.55;
/// Someone may move this far in the picture before it follows.
const FREE: f32 = 0.14;
/// Two crops nearer than this, in shares of their size, are the same picture.
const SAME: f32 = 0.08;
/// Nothing is enlarged further.
const MOST_ENLARGED: f32 = 3.0;
const SMALLEST: f32 = 0.34;

fn median(mut values: Vec<f32>) -> f32 {
    values.sort_by(f32::total_cmp);
    values.get(values.len() / 2).copied().unwrap_or(0.0)
}

/// How high the crop is for a face, or several in `around`, so that a part of
/// the video with this ratio and height shows them well; both are shares of
/// the camera's picture: width, height.
fn size_for(
    scene: &Scene,
    face: f32,
    around: &Area,
    ratio: f32,
    pixels: u32,
    wanted: f32,
) -> (f32, f32) {
    let wide = ratio / scene.ratio();
    let largest = 1f32.min(1.0 / wide);
    let sharp = pixels as f32 / MOST_ENLARGED / scene.size.1.max(1) as f32;
    let whole_heads = around.height + face * (HAIR + CHIN);
    // From ear to ear, and some room.
    let across = (around.width + face * 0.9) / wide;
    let height = (face / wanted)
        .max(whole_heads)
        .max(across)
        .max(sharp)
        .max(SMALLEST)
        .min(largest);
    (height * wide, height)
}

/// The crop of this size that shows `around` best.
fn placed(around: &Area, face: f32, (width, height): (f32, f32)) -> Area {
    let (x, middle) = around.center();
    let mut y = middle - EYES * height;
    // Nobody's head or chin is cut off, if there is room for both.
    y = y.max(around.bottom() + face * CHIN - height);
    y = y.min(around.y - face * HAIR);
    Area {
        x: (x - width / 2.0).clamp(0.0, 1.0 - width),
        y: y.clamp(0.0, 1.0 - height),
        width,
        height,
    }
}

/// Follows what must be seen with a crop of one size.
fn follow(wanted: &[(f64, Area)], start: f64) -> Vec<Key> {
    let Some((_, first)) = wanted.first() else {
        return vec![Key {
            at: start,
            area: WHOLE,
            glide: 0.0,
        }];
    };
    let (width, height) = (first.width, first.height);
    let about = |from: usize, count: usize| {
        let part = &wanted[from.min(wanted.len() - 1)..(from + count).min(wanted.len())];
        Area {
            x: median(part.iter().map(|w| w.1.x).collect()),
            y: median(part.iter().map(|w| w.1.y).collect()),
            width,
            height,
        }
    };
    let mut held = about(0, 8);
    let mut keys = vec![Key {
        at: start,
        area: held,
        glide: 0.0,
    }];
    let off = |area: &Area, held: &Area| {
        ((area.x - held.x) / width)
            .abs()
            .max((area.y - held.y) / height * 0.8)
            .max((held.y - area.y) / height * 0.8)
    };
    let mut free_from = f64::NEG_INFINITY;
    let mut at = 0;
    while at < wanted.len() {
        let now = about(at.saturating_sub(1), 3);
        let away = wanted[at..].iter().take(4);
        let away = away.clone().count() == 4 && away.clone().all(|w| off(&w.1, &held) > FREE);
        if off(&now, &held) > FREE && away && wanted[at].0 >= free_from {
            let next = about(at + 2, 8);
            let far = f64::from(off(&next, &held));
            // A step aside takes a second; across the picture a little more.
            let glide = (0.6 + far * 1.2).min(1.8);
            let from = wanted[at].0.max(start);
            keys.push(Key {
                at: from,
                area: next,
                glide,
            });
            held = next;
            free_from = from + glide;
        }
        at += 1;
    }
    keys
}

/// Whether one picture could go on as the other: both show the same part of
/// the camera's picture, near enough that nobody would notice.
pub fn alike(before: &Composed, after: &Composed) -> bool {
    let near = |(one, other): (&Pane, &Pane)| {
        let last = one.keys.last().map_or(WHOLE, |key| key.area);
        let first = other.keys.first().map_or(WHOLE, |key| key.area);
        let (from, to) = (last.center(), first.center());
        one.place == other.place
            && (from.0 - to.0).abs() <= last.width * SAME
            && (from.1 - to.1).abs() <= last.height * SAME
            && (first.height / last.height.max(1e-6) - 1.0).abs() <= SAME * 1.5
    };
    before.blurred == after.blurred
        && before.panes.len() == after.panes.len()
        && before.panes.iter().zip(&after.panes).all(near)
}

/// Frames some people together in one part of the video. None if they don't
/// all fit.
fn frame(
    scene: &Scene,
    people: &[u32],
    span: (f64, f64),
    (ratio, pixels): (f32, u32),
    settings: &DirectorSettings,
) -> Option<Vec<Key>> {
    let looks: Vec<Vec<(f64, Area)>> = people.iter().map(|p| scene.looks(*p, span)).collect();
    if looks.iter().any(Vec::is_empty) {
        return None;
    }
    let faces = looks.iter().flatten();
    let face = median(faces.map(|look| look.1.height).collect());
    // Where each was last seen counts while someone is hidden.
    let mut times: Vec<f64> = looks.iter().flatten().map(|look| look.0).collect();
    times.sort_by(f64::total_cmp);
    times.dedup_by(|a, b| (*a - *b).abs() < 0.05);
    let around: Vec<(f64, Area)> = times
        .into_iter()
        .filter_map(|at| {
            let each = looks.iter().map(|looks| {
                let next = looks.partition_point(|l| l.0 <= at + 0.05);
                looks[next.saturating_sub(1)].1
            });
            Some((at, each.reduce(|a, b| a.with(&b))?))
        })
        .collect();
    let usual = Area {
        x: 0.0,
        y: 0.0,
        width: median(around.iter().map(|a| a.1.width).collect()),
        height: median(around.iter().map(|a| a.1.height).collect()),
    };
    let wanted = match people.len() {
        1 => settings.framing.face(),
        // Several are shown from a little further away.
        _ => settings.framing.face() * 0.8,
    };
    let size = size_for(scene, face, &usual, ratio, pixels, wanted);
    if people.len() > 1 && usual.width + face * 0.35 > size.0 {
        return None;
    }
    let wanted: Vec<(f64, Area)> = around
        .iter()
        .map(|(at, area)| (*at, placed(area, face, size)))
        .collect();
    Some(follow(&wanted, span.0))
}

/// The whole picture, with blurred edges where its shape differs.
fn whole(scene: &Scene, shape: Shape, start: f64) -> Composed {
    let key = Key {
        at: start,
        area: WHOLE,
        glide: 0.0,
    };
    let (out, own) = (shape.ratio(), scene.ratio());
    let place = match own > out {
        true => Area {
            x: 0.0,
            y: (1.0 - out / own) / 2.0,
            width: 1.0,
            height: out / own,
        },
        false => Area {
            x: (1.0 - own / out) / 2.0,
            y: 0.0,
            width: own / out,
            height: 1.0,
        },
    };
    Composed {
        blurred: place.width.min(place.height) < 0.97,
        panes: vec![Pane {
            place: match place.width.min(place.height) < 0.97 {
                true => place,
                false => WHOLE,
            },
            keys: vec![key],
        }],
    }
}

/// How a shot looks. `by_hand`: what the user chose to show instead.
pub fn compose(
    scene: &Scene,
    view: &View,
    span: (f64, f64),
    by_hand: Option<&[Key]>,
    settings: &DirectorSettings,
) -> Composed {
    let full = |keys: Vec<Key>| Composed {
        blurred: false,
        panes: vec![Pane { place: WHOLE, keys }],
    };
    if let Some(keys) = by_hand.filter(|keys| !keys.is_empty()) {
        return full(keys.to_vec());
    }
    if !settings.reframe {
        return whole(scene, settings.shape, span.0);
    }
    let ratio = settings.shape.ratio();
    let (_, height) = settings.shape.size(settings.short);
    let everyone: Vec<u32>;
    let people = match view {
        View::Whole => {
            everyone = scene
                .cast
                .ids()
                .filter(|person| !scene.looks(*person, span).is_empty())
                .collect();
            &everyone[..]
        }
        view => view.people(),
    };
    // A single face in a wide view says too little about what is shown.
    let framed = match view {
        View::Whole if people.len() < 2 => None,
        _ if people.is_empty() => None,
        _ => frame(scene, people, span, (ratio, height), settings),
    };
    if let Some(keys) = framed {
        return full(keys);
    }
    // Two who sit far apart get half of the video each.
    if let (View::Group(_), [one, other]) = (view, people) {
        let over = ratio < 1.2;
        let (half, high) = if over {
            (ratio * 2.0, height / 2)
        } else {
            (ratio / 2.0, height)
        };
        let one_keys = frame(scene, &[*one], span, (half, high), settings);
        let other_keys = frame(scene, &[*other], span, (half, high), settings);
        if let (Some(one), Some(other)) = (one_keys, other_keys) {
            // Whoever sits on the left comes first.
            let left = |keys: &[Key]| keys[0].area.center().0;
            let (first, second) = if left(&one) <= left(&other) {
                (one, other)
            } else {
                (other, one)
            };
            let part = |second: bool| {
                let after = if second { 0.5 } else { 0.0 };
                match over {
                    true => Area {
                        x: 0.0,
                        y: after,
                        width: 1.0,
                        height: 0.5,
                    },
                    false => Area {
                        x: after,
                        y: 0.0,
                        width: 0.5,
                        height: 1.0,
                    },
                }
            };
            return Composed {
                blurred: false,
                panes: vec![
                    Pane {
                        place: part(false),
                        keys: first,
                    },
                    Pane {
                        place: part(true),
                        keys: second,
                    },
                ],
            };
        }
    }
    whole(scene, settings.shape, span.0)
}

/// A crop chosen by hand, made to fit the shape of the video and the picture.
pub fn fitted(area: Area, size: (u32, u32), shape: Shape) -> Area {
    let wide = shape.ratio() * size.1.max(1) as f32 / size.0.max(1) as f32;
    let largest = 1f32.min(1.0 / wide);
    let height = area.height.clamp(0.12, 1.0).min(largest);
    let width = height * wide;
    let (x, y) = area.center();
    Area {
        x: (x - width / 2.0).clamp(0.0, 1.0 - width),
        y: (y - height / 2.0).clamp(0.0, 1.0 - height),
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::super::cast::tests::face;
    use super::super::cast::{Basis, Link, Speaker};
    use super::*;

    fn speaker(voice: usize) -> Speaker {
        Speaker {
            id: voice as u32 + 1,
            voice,
            name: None,
            faces: vec![Link {
                camera: 0,
                track: voice,
                basis: Basis::Voice,
                sure: 0.9,
            }],
        }
    }

    fn composed(faces: Vec<FaceTrack>, view: View, settings: &DirectorSettings) -> Composed {
        let cast = Cast {
            speakers: (0..faces.len()).map(speaker).collect(),
            ..Cast::default()
        };
        let seen = Seen {
            faces,
            cuts: Vec::new(),
        };
        let scene = Scene {
            seen: &seen,
            clock: Clock::default(),
            camera: 0,
            size: (1920, 1080),
            cast: &cast,
        };
        compose(&scene, &view, (0.0, 10.0), None, settings)
    }

    fn inside(area: &Area) -> bool {
        area.x >= -1e-5 && area.y >= -1e-5 && area.right() <= 1.00001 && area.bottom() <= 1.00001
    }

    #[test]
    fn one_person_fills_the_video_with_their_head_whole() {
        for shape in Shape::ALL {
            let settings = DirectorSettings {
                shape,
                ..Default::default()
            };
            let found = composed(vec![face(0.8, 0.0, 10.0, &[])], View::One(1), &settings);
            assert_eq!(found.panes.len(), 1);
            let area = found.panes[0].keys[0].area;
            let ratio = area.width * 1920.0 / (area.height * 1080.0);
            assert!((ratio - shape.ratio()).abs() < 0.02, "{shape:?} {area:?}");
            assert!(inside(&area));
            // The face of the test is at 0.8..0.9 and 0.3..0.48.
            assert!(area.x < 0.79 && area.right() > 0.91, "{shape:?} {area:?}");
            assert!(area.y < 0.25 && area.bottom() > 0.55, "{shape:?} {area:?}");
        }
    }

    #[test]
    fn small_movements_do_not_move_the_picture() {
        let mut still = face(0.5, 0.0, 10.0, &[]);
        for (n, look) in still.looks.iter_mut().enumerate() {
            look.area.x += if n % 2 == 0 { 0.012 } else { -0.012 };
        }
        let found = composed(vec![still], View::One(1), &DirectorSettings::default());
        assert_eq!(found.panes[0].keys.len(), 1);
    }

    #[test]
    fn someone_who_moves_is_followed_once_and_smoothly() {
        let mut moved = face(0.2, 0.0, 10.0, &[]);
        for look in moved.looks.iter_mut().filter(|l| l.at > 5.0) {
            look.area.x += 0.4;
        }
        let found = composed(vec![moved], View::One(1), &DirectorSettings::default());
        let keys = &found.panes[0].keys;
        assert_eq!(keys.len(), 2, "{keys:?}");
        assert!((keys[1].at - 5.1).abs() < 0.5);
        // The same size all the time, and no jump from picture to picture.
        assert_eq!(keys[0].area.height, keys[1].area.height);
        let places = (0..300).map(|n| area_at(keys, f64::from(n) / 30.0).x);
        let places: Vec<f32> = places.collect();
        let step = places
            .windows(2)
            .map(|p| (p[1] - p[0]).abs())
            .fold(0.0, f32::max);
        assert!(step < 0.03, "{step}");
        let end = area_at(keys, 9.0);
        assert!(end.x < 0.6 && end.right() > 0.7, "{end:?}");
    }

    #[test]
    fn a_face_that_is_lost_leaves_the_picture_where_it_was() {
        // Seen for three seconds only, then hidden.
        let found = composed(
            vec![face(0.5, 0.0, 3.0, &[])],
            View::One(1),
            &DirectorSettings::default(),
        );
        let keys = &found.panes[0].keys;
        assert_eq!(area_at(keys, 1.0), area_at(keys, 9.0));
    }

    #[test]
    fn two_far_apart_share_a_vertical_video_and_two_near_share_a_crop() {
        let far = || vec![face(0.75, 0.0, 10.0, &[]), face(0.1, 0.0, 10.0, &[])];
        let group = || View::Group(vec![1, 2]);
        let settings = DirectorSettings::default();
        let found = composed(far(), group(), &settings);
        assert_eq!(found.panes.len(), 2);
        // Who sits on the left is on top.
        assert!(found.panes[0].keys[0].area.center().0 < 0.5);
        assert_eq!(found.panes[1].place.y, 0.5);
        assert!(found.panes.iter().all(|p| inside(&p.keys[0].area)));
        let near = vec![face(0.42, 0.0, 10.0, &[]), face(0.54, 0.0, 10.0, &[])];
        assert_eq!(composed(near, group(), &settings).panes.len(), 1);
        // In a wide video there is room for both.
        let wide = DirectorSettings {
            shape: Shape::Wide,
            ..settings
        };
        assert_eq!(composed(far(), group(), &wide).panes.len(), 1);
    }

    #[test]
    fn a_whole_wide_picture_gets_blurred_edges_in_a_vertical_video() {
        let found = composed(vec![], View::Whole, &DirectorSettings::default());
        assert!(found.blurred);
        let place = found.panes[0].place;
        assert!((place.height - 0.3164).abs() < 0.001, "{place:?}");
        let wide = DirectorSettings {
            shape: Shape::Wide,
            ..Default::default()
        };
        let found = composed(vec![], View::Whole, &wide);
        assert!(!found.blurred);
        assert_eq!(found.panes[0].place, WHOLE);
    }

    /// In every shape, one person, several and the whole scene are shown
    /// without being stretched, with whole heads and free space over them.
    #[test]
    fn nothing_is_stretched_or_cut_off_in_any_shape() {
        let faces = || vec![face(0.3, 0.0, 10.0, &[]), face(0.62, 0.0, 10.0, &[])];
        for shape in Shape::ALL {
            let settings = DirectorSettings {
                shape,
                ..Default::default()
            };
            let (width, height) = shape.size(1080);
            for view in [View::One(1), View::Group(vec![1, 2]), View::Whole] {
                let found = composed(faces(), view.clone(), &settings);
                for pane in &found.panes {
                    let area = pane.keys[0].area;
                    assert!(inside(&area), "{shape:?} {view:?} {area:?}");
                    let across = pane.place.width * width as f32 / (area.width * 1920.0);
                    let down = pane.place.height * height as f32 / (area.height * 1080.0);
                    let stretched = (across / down - 1.0).abs();
                    assert!(stretched < 0.02, "{shape:?} {view:?}: {stretched}");
                }
                // Each face, with its hair and chin, is in one of the parts.
                let shown: &[usize] = match view {
                    View::One(_) => &[0],
                    _ => &[0, 1],
                };
                for person in shown {
                    let area = faces()[*person].looks[0].area;
                    let whole = found.panes.iter().any(|pane| {
                        let crop = pane.keys[0].area;
                        crop.x <= area.x
                            && crop.right() >= area.right()
                            && crop.y <= area.y - area.height * 0.3
                            && crop.bottom() >= area.bottom() + area.height * 0.4
                    });
                    assert!(whole, "{shape:?} {view:?}: {:?}", found.panes);
                }
            }
        }
    }

    #[test]
    fn only_nearly_the_same_picture_is_the_same() {
        let settings = DirectorSettings::default();
        let at = |x: f32| composed(vec![face(x, 0.0, 10.0, &[])], View::One(1), &settings);
        assert!(alike(&at(0.4), &at(0.4)));
        assert!(alike(&at(0.4), &at(0.41)));
        assert!(!alike(&at(0.4), &at(0.5)));
        let whole = composed(Vec::new(), View::Whole, &settings);
        assert!(alike(&whole, &whole) && !alike(&at(0.4), &whole));
        // Nearer is another picture, although it is about the same point.
        let wide = |framing| {
            let settings = DirectorSettings {
                shape: Shape::Wide,
                framing,
                ..settings
            };
            composed(vec![face(0.4, 0.0, 10.0, &[])], View::One(1), &settings)
        };
        use super::super::settings::Framing;
        assert!(!alike(&wide(Framing::Medium), &wide(Framing::Near)));
    }

    #[test]
    fn a_crop_by_hand_keeps_the_shape_and_stays_in_the_picture() {
        let wish = Area {
            x: 0.9,
            y: -0.4,
            width: 0.5,
            height: 0.7,
        };
        let area = fitted(wish, (1920, 1080), Shape::Vertical);
        assert!(inside(&area));
        assert!((area.width * 1920.0 / (area.height * 1080.0) - 0.5625).abs() < 0.01);
    }
}
