//! Follows faces from picture to picture, so that each keeps its number while
//! it is seen. Numbers are given anew for every project: nobody is recognized.

use super::face::{Area, Face};

/// A face not found for so long is gone, in seconds.
const GONE_AFTER: f64 = 1.2;
/// A face that moved further than so many of its own sizes is another one.
const REACH: f32 = 1.1;
/// A face that grew or shrank more than this is another one.
const GROWTH: f32 = 1.9;
/// Faces seen less often than this were mistakes.
const LEAST_SEEN: usize = 3;

/// A face at a moment.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Glimpse {
    /// Seconds.
    pub at: f64,
    pub area: Area,
    /// How sure it is that this is a face.
    pub sure: f32,
    /// How far it looks at the camera.
    pub frontal: f32,
}

/// One face for as long as it is seen.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Track {
    pub id: u32,
    pub glimpses: Vec<Glimpse>,
}

impl Track {
    pub fn start(&self) -> f64 {
        self.glimpses.first().map_or(0.0, |g| g.at)
    }

    pub fn end(&self) -> f64 {
        self.glimpses.last().map_or(0.0, |g| g.at)
    }

    /// Where the face is at a moment, between the glimpses around it. Before
    /// the first and after the last there is nothing.
    pub fn at(&self, at: f64) -> Option<Glimpse> {
        let next = self.glimpses.partition_point(|g| g.at < at);
        let after = self.glimpses.get(next)?;
        if next == 0 || after.at == at {
            return (after.at - at < 1e-6).then_some(*after);
        }
        let before = &self.glimpses[next - 1];
        let share = ((at - before.at) / (after.at - before.at)) as f32;
        let between = |a: f32, b: f32| a + (b - a) * share;
        Some(Glimpse {
            at,
            area: before.area.towards(&after.area, share),
            sure: between(before.sure, after.sure),
            frontal: between(before.frontal, after.frontal),
        })
    }

    /// Like [`Self::at`], and where it was nearest to that moment otherwise.
    pub fn near(&self, at: f64) -> Option<Glimpse> {
        self.at(at).or_else(|| {
            let first = self.glimpses.first()?;
            Some(if at < first.at {
                *first
            } else {
                *self.glimpses.last()?
            })
        })
    }
}

/// One number of a face that moves steadily, and how it changes: a Kalman
/// filter for a place and its speed.
#[derive(Debug, Clone, Copy)]
struct Moving {
    place: f64,
    speed: f64,
    /// How unsure the place is, both together, and the speed.
    unsure: [f64; 3],
}

impl Moving {
    fn new(place: f32) -> Self {
        Self {
            place: f64::from(place),
            speed: 0.0,
            unsure: [1.0, 0.0, 4.0],
        }
    }

    /// `jolt`: how much the speed may change.
    fn on(&mut self, time: f64, jolt: f64) {
        self.place += self.speed * time;
        let [p, both, s] = self.unsure;
        self.unsure = [
            p + time * (2.0 * both + time * s) + jolt * time.powi(3) / 3.0,
            both + time * s + jolt * time * time / 2.0,
            s + jolt * time,
        ];
    }

    fn seen(&mut self, place: f32, noise: f64) {
        let [p, both, s] = self.unsure;
        let (by_place, by_speed) = (p / (p + noise), both / (p + noise));
        let off = f64::from(place) - self.place;
        self.place += by_place * off;
        self.speed += by_speed * off;
        self.unsure = [
            (1.0 - by_place) * p,
            (1.0 - by_place) * both,
            s - by_speed * both,
        ];
    }
}

struct Followed {
    track: Track,
    /// The middle and the size, in sizes of the face when it was first seen.
    moving: [Moving; 4],
    seen_at: f64,
    now: f64,
}

/// The size moves are counted in, so that near and far faces are alike.
fn measure(area: &Area) -> (f32, f32) {
    (area.width.max(1e-4), area.height.max(1e-4))
}

impl Followed {
    fn new(id: u32, at: f64, face: &Face) -> Self {
        let (x, y) = face.area.center();
        let mut new = Self {
            track: Track {
                id,
                glimpses: Vec::new(),
            },
            moving: [x, y, face.area.width, face.area.height].map(Moving::new),
            seen_at: at,
            now: at,
        };
        new.keep(at, face);
        new
    }

    fn expected(&self) -> Area {
        let [x, y, width, height] = self.moving.map(|m| m.place as f32);
        Area {
            x: x - width / 2.0,
            y: y - height / 2.0,
            width,
            height,
        }
    }

    fn on(&mut self, at: f64) {
        let time = at - self.now;
        self.now = at;
        let (width, height) = measure(&self.expected());
        for (moving, size) in self.moving.iter_mut().zip([width, height, width, height]) {
            moving.on(time, f64::from(size * size) * 2.0);
        }
    }

    fn keep(&mut self, at: f64, face: &Face) {
        let (width, height) = measure(&face.area);
        let (x, y) = face.area.center();
        let seen = [x, y, face.area.width, face.area.height];
        for ((moving, seen), size) in self
            .moving
            .iter_mut()
            .zip(seen)
            .zip([width, height, width, height])
        {
            moving.seen(seen, f64::from(size * size) * 0.004);
        }
        self.seen_at = at;
        self.track.glimpses.push(Glimpse {
            at,
            area: face.area,
            sure: face.sure,
            frontal: face.frontal(),
        });
    }

    /// How unlike it is that `face` is this one: below 1 it may be.
    fn unlike(&self, face: &Face) -> f32 {
        let expected = self.expected();
        let (width, height) = measure(&expected);
        let ((x, y), (to_x, to_y)) = (expected.center(), face.area.center());
        let moved = ((to_x - x) / width).hypot((to_y - y) / height) / REACH;
        let grown = (face.area.height / height).ln().abs() / GROWTH.ln();
        if moved >= 1.0 || grown >= 1.0 {
            return f32::INFINITY;
        }
        (moved + 0.5 * grown + 0.5 * (1.0 - expected.shared(&face.area))) / 2.0
    }
}

/// Which row goes with which column so that the whole costs least (the
/// Hungarian method). There may be more columns than rows, not fewer.
fn assign(costs: &[Vec<f64>]) -> Vec<usize> {
    let (rows, columns) = (costs.len(), costs.first().map_or(0, Vec::len));
    let (mut by_row, mut by_column) = (vec![0.0; rows + 1], vec![0.0; columns + 1]);
    let mut taken = vec![0; columns + 1];
    for row in 1..=rows {
        let (mut least, mut used) = (vec![f64::INFINITY; columns + 1], vec![false; columns + 1]);
        let mut way = vec![0; columns + 1];
        let mut column = 0;
        taken[0] = row;
        while taken[column] != 0 {
            used[column] = true;
            let (mut step, mut next) = (f64::INFINITY, 0);
            for other in 1..=columns {
                if used[other] {
                    continue;
                }
                let cost =
                    costs[taken[column] - 1][other - 1] - by_row[taken[column]] - by_column[other];
                if cost < least[other] {
                    (least[other], way[other]) = (cost, column);
                }
                if least[other] < step {
                    (step, next) = (least[other], other);
                }
            }
            for other in 0..=columns {
                if used[other] {
                    by_row[taken[other]] += step;
                    by_column[other] -= step;
                } else {
                    least[other] -= step;
                }
            }
            column = next;
        }
        while column != 0 {
            taken[column] = taken[way[column]];
            column = way[column];
        }
    }
    let mut chosen = vec![0; rows];
    for column in 1..=columns {
        if taken[column] != 0 {
            chosen[taken[column] - 1] = column - 1;
        }
    }
    chosen
}

/// Follows every face of one camera.
#[derive(Default)]
pub struct Tracker {
    next: u32,
    followed: Vec<Followed>,
    done: Vec<Track>,
}

impl Tracker {
    /// The faces found at a moment. Returns each one's number.
    pub fn see(&mut self, at: f64, faces: &[Face]) -> Vec<u32> {
        let (gone, still): (Vec<_>, Vec<_>) = std::mem::take(&mut self.followed)
            .into_iter()
            .partition(|f| at - f.seen_at > GONE_AFTER);
        self.followed = still;
        gone.into_iter().for_each(|f| self.finish(f));
        self.followed.iter_mut().for_each(|f| f.on(at));
        // A face may also belong to nobody followed, at the price of 1.
        let known = self.followed.len();
        let costs: Vec<Vec<f64>> = faces
            .iter()
            .map(|face| {
                let unlike = self.followed.iter().map(|f| f.unlike(face));
                let costs = unlike.map(|u| if u < 1.0 { f64::from(u) } else { 1e6 });
                costs.chain(faces.iter().map(|_| 1.0)).collect()
            })
            .collect();
        let chosen = assign(&costs);
        let mut numbers = Vec::with_capacity(faces.len());
        for (face, chosen) in faces.iter().zip(chosen) {
            if chosen < known {
                self.followed[chosen].keep(at, face);
                numbers.push(self.followed[chosen].track.id);
            } else {
                self.next += 1;
                self.followed.push(Followed::new(self.next, at, face));
                numbers.push(self.next);
            }
        }
        numbers
    }

    /// The picture changed to another one at once: whoever is seen next is
    /// followed anew.
    pub fn cut(&mut self) {
        for followed in std::mem::take(&mut self.followed) {
            self.finish(followed);
        }
    }

    fn finish(&mut self, followed: Followed) {
        if followed.track.glimpses.len() >= LEAST_SEEN {
            self.done.push(followed.track);
        }
    }

    /// Everyone followed, in the order they were first seen.
    pub fn tracks(mut self) -> Vec<Track> {
        self.cut();
        self.done.sort_by_key(|track| track.id);
        self.done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(x: f32, y: f32, size: f32) -> Face {
        Face {
            area: Area {
                x: x - size / 2.0,
                y: y - size / 2.0,
                width: size,
                height: size,
            },
            marks: [(x, y); 5],
            sure: 0.9,
        }
    }

    #[test]
    fn the_cheapest_whole_is_chosen_and_not_each_one_s_cheapest() {
        let costs = [vec![1.0, 2.0, 9.0], vec![1.0, 9.0, 9.0]];
        assert_eq!(assign(&costs), [1, 0]);
        assert!(assign(&[]).is_empty());
    }

    #[test]
    fn two_people_keep_their_numbers_while_they_move() {
        let mut tracker = Tracker::default();
        for step in 0..50 {
            let t = f64::from(step) * 0.2;
            let sway = (t as f32).sin() * 0.04;
            let mut faces = vec![face(0.3 + sway, 0.4, 0.1), face(0.6 - sway, 0.4, 0.1)];
            if step % 2 == 1 {
                faces.reverse();
            }
            let numbers = tracker.see(t, &faces);
            assert_eq!(numbers, if step % 2 == 1 { [2, 1] } else { [1, 2] });
        }
        assert_eq!(tracker.tracks().len(), 2);
    }

    #[test]
    fn a_hand_before_the_face_does_not_end_a_track_but_leaving_does() {
        let mut tracker = Tracker::default();
        for step in 0..30 {
            let hidden = (10..14).contains(&step);
            let faces = [face(0.3, 0.4, 0.1)];
            tracker.see(f64::from(step) * 0.2, if hidden { &[] } else { &faces });
        }
        // Gone for three seconds, and somebody is there again.
        assert_eq!(tracker.see(9.0, &[face(0.3, 0.4, 0.1)]), [2]);
        let tracks = tracker.tracks();
        assert_eq!(tracks.len(), 1);
        let hidden = tracks[0].at(2.4).unwrap();
        assert!((hidden.area.center().0 - 0.3).abs() < 1e-3);
        assert!(tracks[0].at(7.0).is_none() && tracks[0].near(7.0).is_some());
    }

    #[test]
    fn a_face_elsewhere_or_much_larger_is_somebody_else() {
        let mut tracker = Tracker::default();
        assert_eq!(tracker.see(0.0, &[face(0.3, 0.4, 0.1)]), [1]);
        assert_eq!(tracker.see(0.2, &[face(0.6, 0.4, 0.1)]), [2]);
        assert_eq!(tracker.see(0.4, &[face(0.3, 0.4, 0.25)]), [3]);
    }

    #[test]
    fn a_cut_starts_everyone_anew() {
        let mut tracker = Tracker::default();
        for step in 0..5 {
            tracker.see(f64::from(step) * 0.2, &[face(0.3, 0.4, 0.1)]);
        }
        tracker.cut();
        assert_eq!(tracker.see(1.0, &[face(0.3, 0.4, 0.1)]), [2]);
    }
}
