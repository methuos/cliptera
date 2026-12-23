//! When things show in Edit, set by dragging them along the timeline: a text,
//! a blur, what is on top of the video, or one of the hook's moments, by its
//! body or by one of its ends. What is dragged keeps to the video's frames
//! and snaps to what is near. Pure arithmetic; times are timeline seconds.

use super::editor::{AssetKind, EditProject, HookMoment, Id, Layer, MIN_LENGTH};
use super::media::Rational;

/// Times this near a frame, in frames, are on it: they come through the
/// window with less precision.
const NEAR: f64 = 0.05;

/// The frames of a video, to which times are kept.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frames {
    rate: Rational,
}

impl Frames {
    pub fn of(rate: Rational) -> Self {
        Self { rate }
    }

    /// When frame `number` is shown.
    pub fn time(self, number: f64) -> f64 {
        number * f64::from(self.rate.denominator) / f64::from(self.rate.numerator)
    }

    /// How many frames are shown before `t`, with a part of one.
    fn count(self, t: f64) -> f64 {
        t * f64::from(self.rate.numerator) / f64::from(self.rate.denominator)
    }

    pub fn nearest(self, t: f64) -> f64 {
        self.time(self.count(t).round())
    }

    /// The frame that is on the screen at `t`.
    pub fn shown(self, t: f64) -> f64 {
        self.time((self.count(t) + NEAR).floor())
    }

    /// The number of the first frame at `t` or after it: the first one that
    /// shows what starts at `t`, or no longer shows what ends then.
    pub fn first(self, t: f64) -> f64 {
        (self.count(t) - NEAR).ceil()
    }

    /// When that frame is shown.
    pub fn next(self, t: f64) -> f64 {
        self.time(self.first(t))
    }

    /// One frame's length.
    pub fn length(self) -> f64 {
        self.time(1.0)
    }
}

/// What is on the timeline for a time of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timed {
    Text(Id),
    Blur(Id),
    Layer(Id),
    /// One of the hook's moments.
    Moment(Id),
}

/// Where it is held: by its body, which moves it, or by one of its ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Grip {
    #[default]
    Body,
    Start,
    End,
}

/// How far something is dragged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pull {
    pub grip: Grip,
    pub by: f64,
    /// It snaps to what is no further than this; 0 doesn't.
    pub reach: f64,
    /// How far past the intro a moment still counts as at the start.
    pub room: f64,
    /// Where the playhead stands; nothing snaps to it while it moves.
    pub playhead: Option<f64>,
}

/// Where a drag brought something.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pulled {
    /// Where its block is on its row, from and to.
    pub block: (f64, f64),
    /// The part of the timeline it is for: a moment of the hook's intro is
    /// at the start of its row, but a part of the video further on.
    pub span: (f64, f64),
    /// What it snapped to.
    pub guide: Option<f64>,
    /// The frame to look at: its first, or its last while its end is dragged.
    pub look: f64,
}

/// How far a span may go.
struct Limits {
    earliest: f64,
    latest: f64,
}

impl EditProject {
    pub fn frames(&self) -> Frames {
        Frames::of(self.frame_rate())
    }

    /// The shortest anything on the timeline may be, in whole frames.
    fn shortest(&self) -> f64 {
        self.frames().next(MIN_LENGTH)
    }

    /// When something begins that is added at `at` for `length` seconds, and
    /// when it ends: on the frame shown there, for whole frames, within the
    /// video.
    pub(super) fn on_frames(&self, at: f64, length: f64) -> (f64, f64) {
        let frames = self.frames();
        let start = frames.shown(at.max(0.0));
        let end = start + frames.nearest(length);
        let total = self.timeline.length();
        match total > 0.0 && end > total {
            true => (start, frames.nearest(total).max(start + self.shortest())),
            false => (start, end),
        }
    }

    /// What a drag snaps to: the playhead, the ends of the clips and of
    /// everything else that has a time, but not `held` itself.
    fn magnets(&self, held: Option<Timed>, playhead: Option<f64>) -> Vec<f64> {
        let (frames, timeline) = (self.frames(), &self.timeline);
        let mut magnets = vec![0.0];
        magnets.extend(playhead.map(|t| frames.shown(t)));
        // As the export cuts them.
        magnets.extend(timeline.starts().into_iter().map(|t| frames.nearest(t)));
        magnets.push(frames.nearest(timeline.length()));
        let mut add = |item: Timed, (from, to): (f64, f64)| {
            if held != Some(item) {
                magnets.extend([frames.next(from), frames.next(to)]);
            }
        };
        for text in &timeline.texts {
            add(Timed::Text(text.id), (text.start, text.end));
        }
        for blur in &timeline.blurs {
            add(Timed::Blur(blur.id), (blur.start, blur.end));
        }
        for layer in &timeline.layers {
            add(Timed::Layer(layer.id), (layer.start, layer.end));
        }
        for moment in &timeline.hook {
            if let Some(span) = timeline.moment_span(moment) {
                add(Timed::Moment(moment.id), span);
            }
        }
        magnets
    }

    /// Where an edge dragged to `t` goes: on what it snaps to within
    /// `reach`, or on the nearest frame. Whether it snapped.
    /// `from` is where the edge was: it isn't held there.
    pub fn snap(&self, t: f64, from: f64, reach: f64, playhead: Option<f64>) -> (f64, bool) {
        let mut magnets = self.magnets(None, playhead);
        magnets.retain(|magnet| (magnet - from).abs() > self.frames().length());
        match nearest(&magnets, &[t], reach) {
            Some((magnet, _)) => (magnet, true),
            None => (self.frames().nearest(t), false),
        }
    }

    /// When something shows. A moment of the hook: the part of the video it
    /// is.
    pub fn span(&self, item: Timed) -> Option<(f64, f64)> {
        match item {
            Timed::Text(id) => self.text(id).map(|t| (t.start, t.end)),
            Timed::Blur(id) => self.blur(id).map(|b| (b.start, b.end)),
            Timed::Layer(id) => self.layer(id).map(|l| (l.start, l.end)),
            Timed::Moment(id) => {
                let timeline = &self.timeline;
                let moment = timeline.hook.iter().find(|m| m.id == id)?;
                timeline.moment_span(moment)
            }
        }
    }

    /// Drags `item`, from where it is now. `None` if there is no such item.
    pub fn pull(&mut self, item: Timed, pull: &Pull) -> Option<Pulled> {
        if let Timed::Moment(id) = item {
            return self.pull_moment(id, pull);
        }
        let span = self.span(item)?;
        let limits = self.limits(item, span);
        let (span, guide) = self.moved(Some(item), span, &limits, pull);
        self.time(item, span);
        Some(Pulled {
            block: span,
            span,
            guide,
            look: self.look(span, pull.grip),
        })
    }

    fn time(&mut self, item: Timed, (start, end): (f64, f64)) {
        match item {
            Timed::Text(id) => {
                if let Some(text) = self.timeline.texts.iter_mut().find(|t| t.id == id) {
                    (text.start, text.end) = (start, end);
                }
            }
            Timed::Blur(id) => {
                if let Some(blur) = self.timeline.blurs.iter_mut().find(|b| b.id == id) {
                    (blur.start, blur.end) = (start, end);
                }
            }
            Timed::Layer(id) => {
                self.time_layer(id, start, end);
            }
            Timed::Moment(_) => {}
        }
    }

    /// When the frame a drag shows begins.
    fn look(&self, (start, end): (f64, f64), grip: Grip) -> f64 {
        let frames = self.frames();
        match grip {
            Grip::Body | Grip::Start => frames.next(start),
            Grip::End => frames.time(frames.first(end) - 1.0).max(start),
        }
    }

    /// The moment whose picture is the export's at `t`: when its frame
    /// begins, in the clip that frame is of.
    pub fn still(&self, t: f64) -> f64 {
        let (frames, shown) = (self.frames(), self.frames().shown(t));
        let starts = self.timeline.starts().into_iter();
        let mut begun = starts.filter(|start| frames.nearest(*start) <= shown + 1e-9);
        begun.next_back().map_or(shown, |start| shown.max(start))
    }

    /// Within the video: past its end nothing shows. What already hangs over
    /// it, as when its clip was cut, may stay as far as it is. A video on
    /// top keeps to its file.
    fn limits(&self, item: Timed, (start, end): (f64, f64)) -> Limits {
        let frames = self.frames();
        let mut limits = Limits {
            earliest: 0.0,
            latest: frames.nearest(self.timeline.length()).max(end),
        };
        let file = |layer: &Layer| {
            let asset = self.asset(layer.asset)?;
            (asset.kind == AssetKind::Video && layer.part.is_none())
                .then_some((start - layer.from, start - layer.from + asset.duration))
        };
        if let Timed::Layer(id) = item {
            if let Some((from, to)) = self.layer(id).and_then(file) {
                limits.earliest = frames.next(from).clamp(0.0, start.max(0.0));
                limits.latest = limits.latest.min(frames.shown(to).max(end));
            }
        }
        limits
    }

    /// `span` as `pull` leaves it, and what it snapped to.
    fn moved(
        &self,
        item: Option<Timed>,
        (start, end): (f64, f64),
        limits: &Limits,
        pull: &Pull,
    ) -> ((f64, f64), Option<f64>) {
        let (frames, shortest) = (self.frames(), self.shortest());
        let length = end - start;
        let magnets = self.magnets(item, pull.playhead);
        // Where each edge that moves would go.
        let edges = match pull.grip {
            Grip::Body => vec![start + pull.by, end + pull.by],
            Grip::Start => vec![start + pull.by],
            Grip::End => vec![end + pull.by],
        };
        let snapped = nearest(&magnets, &edges, pull.reach);
        // Less than half a frame is no move: it stays exactly as it was.
        if snapped.is_none() && pull.by.abs() < frames.length() / 2.0 {
            return ((start, end), None);
        }
        let to = match snapped {
            // Its other end on a frame, too.
            Some((magnet, 1)) => frames.nearest(magnet - length),
            Some((magnet, _)) => magnet,
            None => frames.nearest(edges[0]),
        };
        let span = match pull.grip {
            Grip::Body => {
                // Its own file doesn't hold back a video moved as a whole.
                let total = frames.nearest(self.timeline.length());
                let last = (limits.latest - length).max(frames.shown(total - length));
                let to = to.clamp(0.0, last.max(0.0));
                (to, to + length)
            }
            Grip::Start => {
                let last = (end - shortest).max(limits.earliest);
                (to.clamp(limits.earliest, last), end)
            }
            Grip::End => {
                let first = start + shortest;
                (start, to.clamp(first, limits.latest.max(first)))
            }
        };
        // Held back, it isn't on what it snapped to.
        let guide = snapped.map(|(magnet, _)| magnet).filter(|magnet| {
            let near = |edge: f64| (edge - magnet).abs() < frames.length() / 2.0;
            match pull.grip {
                Grip::Body => near(span.0) || near(span.1),
                Grip::Start => near(span.0),
                Grip::End => near(span.1),
            }
        });
        (span, guide)
    }

    // ---- the hook's moments ----

    /// Drags a moment. In the intro it changes its place there, or leaves
    /// it, to wait under its part again. Only picked, it joins the intro at
    /// the start of the row, and further along takes the part of the video
    /// it is dragged to. Its ends make that part longer or shorter.
    fn pull_moment(&mut self, id: Id, pull: &Pull) -> Option<Pulled> {
        let timeline = &self.timeline;
        let moment = timeline.hook.iter().find(|m| m.id == id)?.clone();
        let span = timeline.moment_span(&moment)?;
        let length = span.1 - span.0;
        // Where its block is: packed with the others in the intro.
        let at = match moment.placed {
            true => {
                let before = timeline.intro().take_while(|m| m.id != id);
                before.map(|m| timeline.moment_length(m)).sum()
            }
            false => span.0,
        };
        if pull.grip != Grip::Body {
            let limits = self.moment_limits(&moment, span);
            let (new, guide) = self.moved(Some(Timed::Moment(id)), span, &limits, pull);
            self.take(id, moment.clip, new);
            let shift = at - span.0;
            return Some(Pulled {
                block: (new.0 + shift, new.1 + shift),
                span: new,
                guide,
                look: self.look(new, pull.grip),
            });
        }
        let left = (at + pull.by).max(0.0);
        if pull.by.abs() < self.frames().length() / 2.0 {
            return Some(Pulled {
                block: (at, at + length),
                span,
                guide: None,
                look: self.look(span, Grip::Body),
            });
        }
        let others = timeline.intro().filter(|m| m.id != id);
        let intro: f64 = others.map(|m| timeline.moment_length(m)).sum();
        // From its part to the start it has to come at least half the way:
        // a shorter drag takes another part.
        let joins = match span.0 > intro {
            true => (intro + pull.room.max(length)).min((intro + span.0) / 2.0),
            false => intro,
        };
        if moment.placed || left <= joins {
            let room = pull.room.max(length);
            self.timeline.place_moment(id, left, room);
            return Some(Pulled {
                block: (left, left + length),
                span,
                guide: None,
                look: self.look(span, Grip::Body),
            });
        }
        let (clip, new, guide) = self.slide(&moment, span, pull)?;
        self.take(id, clip, new);
        Some(Pulled {
            block: new,
            span: new,
            guide,
            look: self.look(new, Grip::Body),
        })
    }

    /// Makes a moment the part `from..to` of the timeline, in `clip`.
    fn take(&mut self, id: Id, clip: Id, (from, to): (f64, f64)) {
        let timeline = &mut self.timeline;
        let Some(index) = timeline.clips.iter().position(|c| c.id == clip) else {
            return;
        };
        let (start, clip) = (timeline.starts()[index], &timeline.clips[index]);
        let file = |t: f64| (clip.start + (t - start) * clip.speed).clamp(clip.start, clip.end);
        if let Some(moment) = timeline.hook.iter_mut().find(|m| m.id == id) {
            // An end that isn't dragged stays exactly as it is.
            let same = moment.clip == clip.id;
            let keep = |was: f64, now: f64| match same && (was - now).abs() < 1e-6 {
                true => was,
                false => now,
            };
            moment.start = keep(moment.start, file(from));
            moment.end = keep(moment.end, file(to));
            moment.clip = clip.id;
        }
    }

    /// The parts of the video, a clip each, that no other moment has: the
    /// hook takes nothing twice.
    fn free(&self, id: Id) -> Vec<(Id, (f64, f64))> {
        let timeline = &self.timeline;
        let mut free = Vec::new();
        for (clip, start) in timeline.clips.iter().zip(timeline.starts()) {
            let mut parts = vec![(start, start + clip.length())];
            let others = timeline.hook.iter().filter(|m| m.id != id);
            let taken = others.filter(|m| m.clip == clip.id);
            for (from, to) in taken.filter_map(|m| timeline.moment_span(m)) {
                parts = parts
                    .into_iter()
                    .flat_map(|(a, b)| [(a, b.min(from)), (a.max(to), b)])
                    .filter(|(a, b)| b > a)
                    .collect();
            }
            free.extend(parts.into_iter().map(|part| (clip.id, part)));
        }
        free
    }

    /// How far a moment's ends can go: to the ends of its clip, or to the
    /// next moment.
    fn moment_limits(&self, moment: &HookMoment, (from, to): (f64, f64)) -> Limits {
        let middle = (from + to) / 2.0;
        let frames = self.frames();
        let free = self.free(moment.id).into_iter();
        let mut around =
            free.filter(|(clip, (a, b))| *clip == moment.clip && *a <= middle && middle <= *b);
        let (a, b) = around.next().map_or((from, to), |(_, part)| part);
        Limits {
            earliest: frames.next(a).min(from),
            latest: frames.shown(b).max(to),
        }
    }

    /// The free part of the video nearest to where a moment is dragged, as
    /// long as the moment.
    fn slide(
        &self,
        moment: &HookMoment,
        span: (f64, f64),
        pull: &Pull,
    ) -> Option<(Id, (f64, f64), Option<f64>)> {
        let frames = self.frames();
        let length = span.1 - span.0;
        let anywhere = Limits {
            earliest: 0.0,
            latest: f64::MAX,
        };
        let (wanted, guide) = self.moved(Some(Timed::Moment(moment.id)), span, &anywhere, pull);
        let fits = |(clip, (a, b)): (Id, (f64, f64))| {
            let last = b - length;
            if last < a - 1e-6 {
                return None;
            }
            // On frames, unless it fits only just.
            let (low, high) = (frames.next(a), frames.shown(last));
            let start = match low <= high {
                true => wanted.0.clamp(low, high),
                false => a,
            };
            Some((clip, start))
        };
        let (clip, start) = self
            .free(moment.id)
            .into_iter()
            .filter_map(fits)
            .min_by(|a, b| (a.1 - wanted.0).abs().total_cmp(&(b.1 - wanted.0).abs()))?;
        let stays = (start - wanted.0).abs() < 1e-6;
        Some((clip, (start, start + length), guide.filter(|_| stays)))
    }
}

/// The magnet nearest to one of `edges`, no further than `reach`, and that
/// edge's place among them.
fn nearest(magnets: &[f64], edges: &[f64], reach: f64) -> Option<(f64, usize)> {
    let mut best: Option<(f64, f64, usize)> = None;
    for magnet in magnets {
        for (place, edge) in edges.iter().enumerate() {
            let far = (edge - magnet).abs();
            if far < reach && best.is_none_or(|(least, ..)| far < least - 1e-9) {
                best = Some((far, *magnet, place));
            }
        }
    }
    best.map(|(_, magnet, place)| (magnet, place))
}

#[cfg(test)]
mod tests {
    use super::super::editor::tests::asset;
    use super::super::editor::{HookMoment, Timeline};
    use super::*;

    const FRAME: f64 = 1.0 / 30.0;

    /// Two clips of 10 s and 6 s, 30 frames a second, with a text from 2 s to
    /// 5 s, a blur from 6 s to 11 s and a 6 s video on top from 3 s, a second
    /// into its file.
    fn project() -> EditProject {
        let mut p = EditProject {
            assets: vec![asset(1, 10.0, (1920, 1080)), asset(2, 6.0, (1280, 720))],
            next_id: 2,
            ..Default::default()
        };
        p.append(1).unwrap();
        p.append(2).unwrap();
        p.add_text(2.0, 0);
        p.add_blur(6.0);
        let id = p.add_layer(2, 3.0).unwrap();
        assert!(p.time_layer(id, 4.0, 8.0));
        p
    }

    fn text(p: &EditProject) -> Timed {
        Timed::Text(p.timeline.texts[0].id)
    }

    fn blur(p: &EditProject) -> Timed {
        Timed::Blur(p.timeline.blurs[0].id)
    }

    fn layer(p: &EditProject) -> Timed {
        Timed::Layer(p.timeline.layers[0].id)
    }

    /// Dragged without snapping.
    fn free(grip: Grip, by: f64) -> Pull {
        Pull {
            grip,
            by,
            reach: 0.0,
            room: 1.0,
            playhead: Some(0.0),
        }
    }

    fn near((a, b): (f64, f64), (c, d): (f64, f64)) -> bool {
        (a - c).abs() < 1e-6 && (b - d).abs() < 1e-6
    }

    #[track_caller]
    fn pulled(p: &EditProject, item: Timed, pull: Pull, span: (f64, f64)) -> Pulled {
        let mut p = p.clone();
        let pulled = p.pull(item, &pull).unwrap();
        assert!(near(p.span(item).unwrap(), span), "{:?}", p.span(item));
        assert!(near(pulled.span, span), "{pulled:?}");
        pulled
    }

    #[test]
    fn times_are_kept_to_the_frames_of_the_video() {
        let frames = Frames::of(Rational::new(30_000, 1001).unwrap());
        let frame = 1001.0 / 30_000.0;
        assert!((frames.nearest(1.0) - 30.0 * frame).abs() < 1e-9);
        assert!((frames.shown(0.99) - 29.0 * frame).abs() < 1e-9);
        assert!((frames.next(1.0) - 30.0 * frame).abs() < 1e-9);
        // On a frame they stay, however they are rounded.
        for n in 0..5000 {
            let t = frames.time(f64::from(n));
            for near in [t, f64::from(t as f32)] {
                assert_eq!(frames.shown(near), t);
                assert_eq!(frames.next(near), t);
                assert_eq!(frames.nearest(near), t);
            }
        }
    }

    #[test]
    fn a_body_moves_and_keeps_its_length() {
        let p = project();
        for item in [text(&p), blur(&p), layer(&p)] {
            let (start, end) = p.span(item).unwrap();
            // 1.01 s is 30.3 frames.
            pulled(&p, item, free(Grip::Body, 1.01), (start + 1.0, end + 1.0));
            pulled(&p, item, free(Grip::Body, -1.01), (start - 1.0, end - 1.0));
            // No further than the video goes, still as long.
            pulled(&p, item, free(Grip::Body, -99.0), (0.0, end - start));
            let last = 16.0 - (end - start);
            pulled(&p, item, free(Grip::Body, 99.0), (last, 16.0));
            // Held still, it stays exactly as it is.
            pulled(&p, item, free(Grip::Body, 0.01), (start, end));
        }
    }

    #[test]
    fn a_still_picture_is_the_one_the_export_has_there() {
        let mut p = project();
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(p.still(3.0), 3.0) && near(p.still(3.0 + 0.9 * FRAME), 3.0));
        // Cut a third into frame 120: the export begins the second clip with
        // that frame, and the picture there is that clip's first.
        let cut = 120.3 * FRAME;
        assert!(p.split(cut).is_some());
        for t in [120.0, 120.2, 120.9] {
            assert!(near(p.still(t * FRAME), cut), "{t}");
        }
        assert!(near(p.still(119.9 * FRAME), 119.0 * FRAME));
        assert!(near(p.still(121.0 * FRAME), 121.0 * FRAME));
    }

    #[test]
    fn an_end_is_trimmed_and_the_other_stays() {
        let p = project();
        for item in [text(&p), blur(&p), layer(&p)] {
            let (start, end) = p.span(item).unwrap();
            let first = pulled(&p, item, free(Grip::Start, 0.51), (start + 0.5, end));
            assert!((first.look - start - 0.5).abs() < 1e-6);
            let last = pulled(&p, item, free(Grip::End, -0.51), (start, end - 0.5));
            assert!((last.look - (end - 0.5 - FRAME)).abs() < 1e-6);
            pulled(&p, item, free(Grip::Start, -0.51), (start - 0.5, end));
            pulled(&p, item, free(Grip::End, 0.51), (start, end + 0.5));
            // Three frames at least, whichever end is pulled over the other.
            let least = 3.0 * FRAME;
            pulled(&p, item, free(Grip::Start, 99.0), (end - least, end));
            pulled(&p, item, free(Grip::End, -99.0), (start, start + least));
        }
        pulled(&p, text(&p), free(Grip::Start, -99.0), (0.0, 5.0));
        pulled(&p, text(&p), free(Grip::End, 99.0), (2.0, 16.0));
        // The video on top has a second before its start, and one after it.
        pulled(&p, layer(&p), free(Grip::Start, -99.0), (3.0, 8.0));
        pulled(&p, layer(&p), free(Grip::End, 99.0), (4.0, 9.0));
        // Its picture stays where it was.
        let mut p = p.clone();
        p.pull(layer(&p), &free(Grip::Start, -0.5)).unwrap();
        assert!((p.timeline.layers[0].from - 0.5).abs() < 1e-6);
    }

    #[test]
    fn what_is_dragged_snaps_to_what_is_near() {
        let p = project();
        let pull = |grip, by| Pull {
            reach: 0.1,
            playhead: Some(12.51),
            ..free(grip, by)
        };
        // Its start to the blur's, or its end to the clips' cut.
        let start = pulled(&p, text(&p), pull(Grip::Body, 3.95), (6.0, 9.0));
        assert_eq!(start.guide, Some(6.0));
        let end = pulled(&p, text(&p), pull(Grip::Body, 5.05), (7.0, 10.0));
        assert_eq!(end.guide, Some(10.0));
        // To the frame the playhead shows.
        let frame = 375.0 * FRAME;
        let playhead = pulled(&p, text(&p), pull(Grip::Start, 99.0), (4.9, 5.0));
        assert_eq!(playhead.guide, None, "held back before it");
        let playhead = pulled(&p, text(&p), pull(Grip::End, 7.45), (2.0, frame));
        assert!((playhead.guide.unwrap() - frame).abs() < 1e-6);
        // Not to its own ends, and not from further away.
        let own = pulled(
            &p,
            text(&p),
            pull(Grip::Body, 0.06),
            (2.0 + 2.0 * FRAME, 5.0 + 2.0 * FRAME),
        );
        assert_eq!(own.guide, None);
        let far = pulled(&p, text(&p), pull(Grip::End, 0.85), (2.0, 176.0 * FRAME));
        assert_eq!(far.guide, None);
        // An edge of the video itself.
        assert_eq!(p.snap(9.93, 9.0, 0.1, None), (10.0, true));
        assert!(!p.snap(9.88, 9.0, 0.1, None).1);
        assert!(!p.snap(9.93, 10.0, 0.1, None).1, "its own place");
        assert!(!p.snap(12.45, 9.0, 0.1, None).1, "the playhead moves");
    }

    #[test]
    fn what_hangs_over_the_end_can_be_pulled_back() {
        let mut p = project();
        // The second clip is gone: 10 s are left.
        p.timeline.clips.pop();
        pulled(&p, blur(&p), free(Grip::Body, 5.0), (6.0, 11.0));
        pulled(&p, blur(&p), free(Grip::Body, -1.0), (5.0, 10.0));
        pulled(&p, blur(&p), free(Grip::End, 5.0), (6.0, 11.0));
        pulled(&p, blur(&p), free(Grip::End, -1.5), (6.0, 9.5));
        // Wholly past the end it comes back to where it is seen.
        p.timeline.blurs[0].start = 12.0;
        p.timeline.blurs[0].end = 15.0;
        pulled(&p, blur(&p), free(Grip::Body, -0.5), (11.5, 14.5));
    }

    #[test]
    fn a_text_longer_than_the_video_stays_at_its_start() {
        let mut p = project();
        p.timeline.texts[0].end = 30.0;
        p.timeline.texts[0].start = 0.0;
        pulled(&p, text(&p), free(Grip::Body, 3.0), (0.0, 30.0));
        pulled(&p, text(&p), free(Grip::Body, -3.0), (0.0, 30.0));
        assert!(p.pull(Timed::Text(99), &free(Grip::Body, 1.0)).is_none());
    }

    /// A moment from 3 s to 5 s, and one from 7 s to 8 s of the first clip.
    fn hook() -> (EditProject, Id, Id) {
        let mut p = project();
        let a = p.add_to_hook(3.0, 5.0)[0];
        let b = p.add_to_hook(7.0, 8.0)[0];
        (p, a, b)
    }

    #[test]
    fn a_moment_picked_is_moved_and_trimmed_over_the_video() {
        let (p, a, b) = hook();
        let (a, b) = (Timed::Moment(a), Timed::Moment(b));
        // Along the video it takes another part, as long.
        pulled(&p, b, free(Grip::Body, 1.51), (8.5, 9.5));
        // Into the next clip, not across the cut, and never over another.
        pulled(&p, b, free(Grip::Body, 2.4), (9.0, 10.0));
        pulled(&p, b, free(Grip::Body, 2.6), (10.0, 11.0));
        pulled(&p, b, free(Grip::Body, -1.5), (5.5, 6.5));
        pulled(&p, b, free(Grip::Body, -2.4), (5.0, 6.0));
        pulled(&p, a, free(Grip::Body, 9.0), (12.0, 14.0));
        // Its ends stop at the clip's and at the other moment.
        pulled(&p, b, free(Grip::Start, -99.0), (5.0, 8.0));
        pulled(&p, b, free(Grip::End, 99.0), (7.0, 10.0));
        pulled(&p, a, free(Grip::Start, 0.51), (3.5, 5.0));
        pulled(&p, a, free(Grip::End, -99.0), (3.0, 3.1));
        // Snapped to what is near, with its other end on the frames too.
        let pull = Pull {
            reach: 0.1,
            ..free(Grip::Body, 0.95)
        };
        assert_eq!(pulled(&p, b, pull, (8.0, 9.0)).guide, Some(8.0));
        let mut p = p.clone();
        p.pull(b, &free(Grip::Body, 2.6)).unwrap();
        assert_eq!(p.timeline.hook[1].clip, p.timeline.clips[1].id);
        assert_eq!(p.timeline.hook[1].start, 0.0);
    }

    #[test]
    fn a_moment_is_trimmed_at_the_speed_of_its_clip() {
        let (mut p, a, _) = hook();
        p.timeline.clips[0].speed = 2.0;
        // 3 s to 5 s of the file, shown from 1.5 s to 2.5 s.
        let a = Timed::Moment(a);
        assert_eq!(p.span(a), Some((1.5, 2.5)));
        pulled(&p, a, free(Grip::End, 0.5), (1.5, 3.0));
        p.pull(a, &free(Grip::End, 0.5)).unwrap();
        let moment = &p.timeline.hook[0];
        assert!(near((moment.start, moment.end), (3.0, 6.0)));
    }

    #[test]
    fn a_moment_dragged_to_the_start_joins_the_hook() {
        let (p, a, b) = hook();
        let placed = |p: &EditProject| -> Vec<Id> { p.timeline.intro().map(|m| m.id).collect() };
        // Most of the way there: it joins, its part as it was.
        let mut p = p;
        let at = p.pull(Timed::Moment(b), &free(Grip::Body, -6.4)).unwrap();
        assert!(near(at.block, (0.6, 1.6)), "it follows the pointer");
        assert!(near(at.span, (7.0, 8.0)));
        assert_eq!(placed(&p), [b]);
        // A short drag from beside the hook takes another part instead.
        let mut near_it = p.clone();
        near_it.pull(Timed::Moment(a), &free(Grip::Body, -0.5));
        assert_eq!(placed(&near_it), [b]);
        assert_eq!(near_it.span(Timed::Moment(a)), Some((2.5, 4.5)));
        // Before the other or after it, by where it is let go.
        let mut first = p.clone();
        first.pull(Timed::Moment(a), &free(Grip::Body, -3.0));
        assert_eq!(placed(&first), [a, b]);
        let mut last = p.clone();
        last.pull(Timed::Moment(a), &free(Grip::Body, -2.0));
        assert_eq!(placed(&last), [b, a]);
        // Its place in the hook changes, or it leaves it.
        let at = last
            .pull(Timed::Moment(a), &free(Grip::Body, -0.9))
            .unwrap();
        assert!(near(at.block, (0.1, 2.1)));
        assert_eq!(placed(&last), [a, b]);
        last.pull(Timed::Moment(a), &free(Grip::Body, 8.0));
        assert_eq!(placed(&last), [b]);
        assert_eq!(last.span(Timed::Moment(a)), Some((3.0, 5.0)));
    }

    #[test]
    fn a_moment_of_the_hook_is_trimmed_where_it_plays() {
        let (mut p, a, b) = hook();
        for id in [b, a] {
            assert!(p.timeline.place_moment(id, 99.0, 99.0));
        }
        // b plays from 0 to 1, a from 1 to 3.
        let a = Timed::Moment(a);
        let at = p.clone().pull(a, &free(Grip::Start, 0.5)).unwrap();
        assert!(near(at.block, (1.5, 3.0)), "{at:?}");
        assert!(near(at.span, (3.5, 5.0)));
        let at = p.pull(a, &free(Grip::End, 1.0)).unwrap();
        assert!(near(at.block, (1.0, 4.0)));
        assert!((p.timeline.hook_length() - 4.0).abs() < 1e-6);
        assert_eq!(p.exported().moments, 2);
    }

    #[test]
    fn moments_under_the_hooks_own_place_are_picked_by_their_drag() {
        let mut p = project();
        let id = p.add_to_hook(0.0, 2.0)[0];
        let item = Timed::Moment(id);
        // To the right it takes another part, against the start it joins.
        pulled(&p, item, free(Grip::Body, 1.0), (1.0, 3.0));
        p.pull(item, &free(Grip::Body, 0.01)).unwrap();
        assert!(!p.timeline.hook[0].placed, "hardly moved");
        p.pull(item, &free(Grip::Body, -0.2)).unwrap();
        assert!(p.timeline.hook[0].placed);
    }

    #[test]
    fn a_moment_just_as_long_as_its_clip_stays_in_it() {
        let mut p = project();
        // 100 frames and a half.
        p.timeline.clips[0].end = 100.5 * FRAME;
        let clip = p.timeline.clips[0].id;
        p.timeline = Timeline {
            hook: vec![HookMoment {
                id: 50,
                clip,
                start: 0.0,
                end: 100.5 * FRAME,
                placed: false,
            }],
            ..p.timeline.clone()
        };
        let whole = (0.0, 100.5 * FRAME);
        pulled(&p, Timed::Moment(50), free(Grip::Body, 0.5), whole);
        pulled(&p, Timed::Moment(50), free(Grip::End, 0.5), whole);
        pulled(&p, Timed::Moment(50), free(Grip::Start, -0.5), whole);
    }
}
