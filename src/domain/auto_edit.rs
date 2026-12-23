//! Cuts & Subtitles: which parts of a video are quiet, what remains once they are
//! removed, and where the transcribed words land afterwards. Pure arithmetic
//! on seconds.

const SILENCE_DB: f32 = -60.0;
/// Quiet left on each side of a cut so speech is never clipped.
const PADDING: f64 = 0.15;
/// Quiet at least this long is cut, in seconds.
const PAUSE: f64 = 0.5;
/// How far transcribed word times may be off, in seconds.
const WORD_DRIFT: f64 = 1.0;
/// Longest stretch handed to speech recognition at once.
const CHUNK: f64 = 300.0;

/// One transcribed word, in seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

/// A stretch of time `(from, to)` in seconds.
pub type Span = (f64, f64);

/// RMS level of the source in dBFS, one value every `step` seconds.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Loudness {
    pub step: f64,
    pub db: Vec<f32>,
}

impl Loudness {
    /// The level below which this video counts as quiet, judged against its
    /// own loud parts. `None` when nothing is audible.
    fn threshold(&self) -> Option<f32> {
        let mut audible: Vec<f32> = self
            .db
            .iter()
            .copied()
            .filter(|v| *v > SILENCE_DB)
            .collect();
        if audible.is_empty() {
            return None;
        }
        let at = (audible.len() - 1) * 9 / 10;
        let loud = *audible.select_nth_unstable_by(at, f32::total_cmp).1;
        Some((loud - 22.0).clamp(-55.0, -30.0))
    }

    /// The parts with sound, once quiet of at least `pause` seconds is
    /// dropped. `None` when nothing is audible.
    fn audible(&self, duration: f64, pause: f64) -> Option<Vec<Span>> {
        let threshold = self.threshold()?;
        let loud = |i: usize| self.db.get(i).is_some_and(|v| *v >= threshold);
        let mut spans: Vec<Span> = Vec::new();
        for i in 0..self.db.len() {
            // One loud value alone is a click, not sound worth keeping.
            if !loud(i) || !(loud(i + 1) || i > 0 && loud(i - 1)) {
                continue;
            }
            let (from, to) = (i as f64 * self.step, (i + 1) as f64 * self.step);
            match spans.last_mut() {
                Some(last) if from - last.1 < pause => last.1 = to,
                _ => spans.push((from, to)),
            }
        }
        for span in &mut spans {
            span.0 = (span.0 - PADDING).max(0.0);
            span.1 = (span.1 + PADDING).min(duration);
        }
        spans.retain(|(from, to)| to > from);
        // Short lead-ins and tails are pauses too short to cut.
        if let Some(first) = spans.first_mut().filter(|s| s.0 < pause) {
            first.0 = 0.0;
        }
        if let Some(last) = spans.last_mut().filter(|s| duration - s.1 < pause) {
            last.1 = duration;
        }
        Some(spans).filter(|s| !s.is_empty())
    }

    /// The parts of the video to keep. A silent video is kept whole.
    pub fn keep(&self, duration: f64) -> Vec<Span> {
        self.audible(duration, PAUSE)
            .unwrap_or_else(|| vec![(0.0, duration)])
    }

    /// The stretches with sound in them, parted by pauses: what subtitles are
    /// written from. Speech, singing and shouting over a game are all sound;
    /// only silence is skipped.
    pub fn sound(&self, duration: f64) -> Vec<Span> {
        self.audible(duration, PAUSE).unwrap_or_default()
    }

    /// Stretches to transcribe: long silence is skipped, and splits fall on
    /// the quietest point available so no word is cut in half.
    pub fn speech_chunks(&self, duration: f64) -> Vec<Span> {
        let mut chunks: Vec<Span> = Vec::new();
        for (from, to) in self.audible(duration, 3.0).unwrap_or_default() {
            match chunks.last_mut() {
                Some(last) if from - last.1 < 10.0 && to - last.0 <= CHUNK => last.1 = to,
                _ => chunks.push((from, to)),
            }
        }
        let mut split = Vec::new();
        for (mut from, to) in chunks {
            while to - from > CHUNK {
                let at = self.quietest(from + CHUNK * 0.8, from + CHUNK);
                split.push((from, at));
                from = at;
            }
            split.push((from, to));
        }
        split
    }

    /// The quietest moment of a stretch.
    pub fn quietest(&self, from: f64, to: f64) -> f64 {
        let first = (from / self.step).ceil() as usize;
        let last = ((to / self.step) as usize).min(self.db.len());
        (first..last)
            .min_by(|a, b| self.db[*a].total_cmp(&self.db[*b]))
            .map_or(to, |i| i as f64 * self.step)
    }
}

/// The longest piece recognised at once. Whisper listens to 30 s at a time;
/// shorter pieces leave it nothing to get lost in.
pub const PIECE: f64 = 27.0;
/// The longest piece whose language is told at once.
pub const PASSAGE: f64 = 8.0;
/// Sound kept around what is spoken.
const MARGIN: f64 = 0.2;

/// Pieces to recognise, made of the stretches with sound. They begin and end
/// in pauses; `quietest` finds a place to part speech that goes
/// on for longer than [`PIECE`].
pub fn pieces(speech: &[Span], duration: f64, quietest: impl Fn(f64, f64) -> f64) -> Vec<Span> {
    let near =
        |silence: f64, last: Span| silence < 2.4 || (silence < 5.4 && last.1 - last.0 < 10.0);
    grouped(speech, duration, PIECE, near, quietest)
}

/// Pieces whose language is told. Someone else may go on in another language
/// after any pause.
pub fn passages(speech: &[Span], duration: f64, quietest: impl Fn(f64, f64) -> f64) -> Vec<Span> {
    /// The shortest pause that parts them.
    const TURN: f64 = 0.6;
    grouped(
        speech,
        duration,
        PASSAGE,
        |silence, _| silence < TURN,
        quietest,
    )
}

/// Stretches of speech with a margin, joined while `near` (the silence between
/// them, the piece so far) and the result is no longer than `longest`.
fn grouped(
    speech: &[Span],
    duration: f64,
    longest: f64,
    near: impl Fn(f64, Span) -> bool,
    quietest: impl Fn(f64, f64) -> f64,
) -> Vec<Span> {
    let mut pieces: Vec<Span> = Vec::new();
    let mut said_until = f64::NEG_INFINITY;
    for (said_from, said_to) in speech {
        let mut from = (said_from - MARGIN).max(0.0);
        let to = (said_to + MARGIN).min(duration);
        let silence = said_from - said_until;
        said_until = *said_to;
        if let Some(last) = pieces.last_mut() {
            if near(silence, *last) && to - last.0 <= longest {
                last.1 = to.max(last.1);
                continue;
            }
            from = from.max(last.1);
        }
        while to - from > longest {
            let at = quietest(from + longest * 0.7, from + longest);
            let at = at.clamp(from + longest * 0.5, from + longest);
            pieces.push((from, at));
            from = at;
        }
        if to - from > 0.1 {
            pieces.push((from, to));
        }
    }
    pieces
}

/// Neighbours are heard together, not across a long silence.
fn belong(last: Span, next: Span, longest: f64) -> bool {
    let silence = next.0 - last.1;
    let near = silence < 2.0 || (silence < 5.0 && last.1 - last.0 < 10.0);
    near && next.1 - last.0 <= longest
}

/// Joins neighbouring pieces of the same kind.
pub fn join<K: PartialEq + Copy>(pieces: &[(Span, K)], longest: f64) -> Vec<(Span, K)> {
    let mut joined: Vec<(Span, K)> = Vec::new();
    for (span, kind) in pieces {
        match joined.last_mut() {
            Some((last, of)) if of == kind && belong(*last, *span, longest) => last.1 = span.1,
            _ => joined.push((*span, *kind)),
        }
    }
    joined
}

/// Words come one after the other, and one is over when the next one begins.
pub fn in_order(words: &mut [Word]) {
    for i in 1..words.len() {
        words[i].start = words[i].start.max(words[i - 1].start);
    }
    for i in 0..words.len() {
        let next = words.get(i + 1).map(|w| w.start);
        let word = &mut words[i];
        if let Some(next) = next {
            // A short gap is the word's own end.
            if next - word.end < 0.3 {
                word.end = next;
            }
            word.end = word.end.min(next);
        }
        word.end = word.end.max(word.start);
    }
}

/// Words are said where there is sound, so ones that seem to be said in a
/// pause, or across one, are moved to the stretch of sound they belong to.
pub fn snap(words: &mut [Word], speech: &[Span]) {
    /// How far a word may lie beside its stretch.
    const NEAR: f64 = 0.4;
    /// How early a word that follows a pause may seem to begin before it.
    const EARLY: f64 = 0.35;
    for word in words {
        let begins = speech
            .iter()
            .find(|(from, to)| word.start >= *from && word.start < *to);
        // The last stretch that has begun when the word is over.
        let ends = speech.iter().rfind(|(from, _)| *from < word.end);
        match (begins, ends) {
            (Some((_, pause)), Some((from, _))) if *from > word.start => {
                if pause - word.start <= EARLY {
                    word.start = *from;
                } else {
                    word.end = *pause;
                }
            }
            (Some((_, pause)), _) => word.end = word.end.min(*pause),
            (None, Some((from, to))) if *from > word.start => {
                word.start = *from;
                word.end = word.end.min(*to);
            }
            (None, _) => {
                let next = speech.iter().find(|(from, _)| *from >= word.start);
                if let Some((from, _)) = next.filter(|(from, _)| from - word.start <= NEAR) {
                    let length = word.end - word.start;
                    word.start = *from;
                    word.end = word.end.max(from + length.min(0.2));
                }
            }
        }
    }
}

/// Consecutive parts of `every` seconds covering the whole video; what is left
/// over becomes a shorter last part. With a known frame rate the edges fall
/// halfway between two frames, so every frame lands in exactly one part.
pub fn split(duration: f64, every: f64, frame_rate: Option<f64>) -> Vec<Span> {
    let frame = frame_rate
        .filter(|rate| *rate > 0.0)
        .map_or(0.0, |rate| 1.0 / rate);
    let edge = |t: f64| {
        if frame > 0.0 {
            ((t / frame).round() - 0.5) * frame
        } else {
            t
        }
    };
    let mut parts = Vec::new();
    let mut from = 0.0;
    let mut n = 1.0;
    // Less than a frame is rounding in the container, not a remainder.
    while every > 0.0 && duration - n * every > frame.max(0.02) {
        let to = edge(n * every);
        parts.push((from, to));
        from = to;
        n += 1.0;
    }
    parts.push((from, duration));
    parts
}

/// The words spoken in one part; a word across an edge belongs to one side.
pub fn words_within(words: &[Word], (from, to): Span) -> Vec<Word> {
    words
        .iter()
        .filter(|w| {
            let middle = (w.start + w.end) / 2.0;
            middle >= from && middle < to
        })
        .cloned()
        .collect()
}

pub fn length(spans: &[Span]) -> f64 {
    spans.iter().map(|(from, to)| to - from).sum()
}

/// Words re-timed to the edited video. Transcribed times are approximate, so a
/// word next to a cut moves to the nearest kept part; one far from any sound
/// was imagined by the transcriber and is dropped.
pub fn place(words: &[Word], kept: &[Span]) -> Vec<Word> {
    // Where each part begins in the edited video.
    let mut length = 0.0;
    let begins: Vec<f64> = kept
        .iter()
        .map(|(from, to)| {
            let begins = length;
            length += to - from;
            begins
        })
        .collect();
    let placed = |word: &Word| {
        // The parts are in order: of those before the word the last is the
        // nearest, and of those after it the first.
        let near = kept.partition_point(|(_, to)| *to <= word.start);
        let mut best: Option<(f64, usize)> = None;
        for (i, (from, to)) in kept.iter().enumerate().skip(near.saturating_sub(1)) {
            // Positive: seconds shared. Negative: seconds apart.
            let shared = word.end.min(*to) - word.start.max(*from);
            if best.is_none_or(|(most, _)| shared > most) {
                best = Some((shared, i));
            }
            if *from >= word.end {
                break;
            }
        }
        let (_, i) = best.filter(|(shared, _)| *shared > -WORD_DRIFT)?;
        let (from, to) = kept[i];
        // Inside the part, so it is shown before the cut.
        let start = word.start.clamp(from, (to - 0.2).max(from));
        Some(Word {
            text: word.text.clone(),
            start: begins[i] + start - from,
            end: begins[i] + word.end.clamp(start, to) - from,
        })
    };
    words.iter().filter_map(placed).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speech at -20 dB, room noise at -55 dB elsewhere.
    fn loudness(seconds: f64, speech: &[Span]) -> Loudness {
        let step = 0.05;
        let db = (0..(seconds / step).round() as usize)
            .map(|i| {
                let t = (i as f64 + 0.5) * step;
                if speech.iter().any(|(a, b)| t >= *a && t < *b) {
                    -20.0
                } else {
                    -55.0
                }
            })
            .collect();
        Loudness { step, db }
    }

    fn close(a: &[Span], b: &[Span]) {
        assert_eq!(a.len(), b.len(), "{a:?} {b:?}");
        for (x, y) in a.iter().zip(b) {
            assert!(
                (x.0 - y.0).abs() < 0.06 && (x.1 - y.1).abs() < 0.06,
                "{a:?} {b:?}"
            );
        }
    }

    #[test]
    fn pauses_are_cut_and_speech_keeps_its_edges() {
        // Pauses: 2 s lead-in, 1 s, 0.4 s, 0.6 s, 3 s tail.
        let speech = [(2.0, 4.0), (5.0, 7.0), (7.4, 9.4), (10.0, 12.0)];
        let l = loudness(15.0, &speech);
        close(&l.keep(15.0), &[(1.85, 4.15), (4.85, 9.55), (9.85, 12.15)]);
    }

    #[test]
    fn silent_and_constantly_loud_videos_are_kept_whole() {
        let silent = Loudness {
            step: 0.05,
            db: vec![-100.0; 200],
        };
        close(&silent.keep(10.0), &[(0.0, 10.0)]);
        assert!(silent.speech_chunks(10.0).is_empty());
        let loud = loudness(10.0, &[(0.0, 10.0)]);
        close(&loud.keep(10.0), &[(0.0, 10.0)]);
    }

    #[test]
    fn subtitles_hear_all_sound_and_skip_only_silence() {
        // A song plays throughout: all of it is heard.
        let song = loudness(60.0, &[(0.0, 60.0)]);
        close(&song.sound(60.0), &[(0.0, 60.0)]);
        // Talk with pauses: each stretch keeps its edges.
        let talk = loudness(15.0, &[(2.0, 4.0), (5.0, 7.0), (7.4, 9.4)]);
        close(&talk.sound(15.0), &[(1.85, 4.15), (4.85, 9.55)]);
        // Nothing to hear in silence.
        let silent = Loudness {
            step: 0.05,
            db: vec![-100.0; 200],
        };
        assert!(silent.sound(10.0).is_empty());
    }

    #[test]
    fn a_single_click_does_not_interrupt_a_pause() {
        let mut l = loudness(10.0, &[(0.0, 3.0), (7.0, 10.0)]);
        l.db[100] = -20.0;
        close(&l.keep(10.0), &[(0.0, 3.15), (6.85, 10.0)]);
    }

    #[test]
    fn long_speech_is_split_at_the_quietest_point() {
        let mut l = loudness(700.0, &[(0.0, 700.0)]);
        // 270 s and 520 s.
        l.db[5400] = -50.0;
        l.db[10400] = -50.0;
        close(
            &l.speech_chunks(700.0),
            &[(0.0, 270.0), (270.0, 520.0), (520.0, 700.0)],
        );
        let gap = loudness(100.0, &[(0.0, 20.0), (60.0, 100.0)]);
        close(&gap.speech_chunks(100.0), &[(0.0, 20.15), (59.85, 100.0)]);
    }

    #[test]
    fn pieces_begin_and_end_in_pauses_and_are_never_too_long() {
        let made = |speech: &[Span]| pieces(speech, 200.0, |from, _| from + 3.0);
        // Neighbours together, up to the limit.
        close(
            &made(&[(1.0, 9.0), (9.5, 20.0), (21.0, 26.0), (27.0, 35.0)]),
            &[(0.8, 26.2), (26.8, 35.2)],
        );
        // Not across a long silence, except for a few words.
        close(
            &made(&[(0.0, 12.0), (15.0, 20.0)]),
            &[(0.0, 12.2), (14.8, 20.2)],
        );
        close(&made(&[(10.0, 11.0), (14.0, 16.0)]), &[(9.8, 16.2)]);
        // Speech without a pause is parted at a quiet moment.
        let long = made(&[(0.0, 100.0)]);
        assert!(long.len() > 3 && long.iter().all(|(a, b)| b - a <= 27.0));
        assert!(long.windows(2).all(|p| p[0].1 == p[1].0));
        assert_eq!((long[0].0, long[long.len() - 1].1), (0.0, 100.2));
        assert!(made(&[]).is_empty());
    }

    #[test]
    fn passages_part_at_every_pause() {
        let speech = [(1.0, 3.0), (3.4, 5.0), (6.0, 7.0), (7.2, 20.0)];
        let made = passages(&speech, 200.0, |from, _| from + 1.0);
        close(&made, &[(0.8, 5.2), (5.8, 7.2), (7.2, 13.8), (13.8, 20.2)]);
        assert!(made.iter().all(|(a, b)| b - a <= PASSAGE));
    }

    #[test]
    fn only_neighbours_of_the_same_kind_are_joined() {
        let pieces = [
            ((0.0, 7.0), 'a'),
            ((7.0, 14.0), 'a'),
            ((14.5, 20.0), 'b'),
            ((20.5, 27.0), 'a'),
            ((27.0, 34.0), 'a'),
            ((34.0, 40.0), 'a'),
            ((41.0, 49.0), 'a'),
            ((60.0, 64.0), 'a'),
        ];
        assert_eq!(
            join(&pieces, PIECE),
            [
                ((0.0, 14.0), 'a'),
                ((14.5, 20.0), 'b'),
                ((20.5, 40.0), 'a'),
                ((41.0, 49.0), 'a'),
                ((60.0, 64.0), 'a'),
            ]
        );
    }

    #[test]
    fn words_move_to_the_speech_they_belong_to() {
        let moved = |start: f64, end: f64| {
            let speech = [(1.0, 2.0), (3.5, 5.0), (9.0, 9.5)];
            let text = "w".into();
            let mut words = [Word { text, start, end }];
            snap(&mut words, &speech);
            let hundredths = |t: f64| (t * 100.0).round() / 100.0;
            (hundredths(words[0].start), hundredths(words[0].end))
        };
        // Inside.
        assert_eq!(moved(1.2, 1.8), (1.2, 1.8));
        // Over before the pause.
        assert_eq!(moved(1.5, 2.3), (1.5, 2.0));
        // It begins in the pause, and is said after it.
        assert_eq!(moved(2.4, 3.8), (3.5, 3.8));
        assert_eq!(moved(3.2, 3.4), (3.5, 3.7));
        // It seems to begin at the very end of what was said before the pause.
        assert_eq!(moved(1.8, 4.0), (3.5, 4.0));
        // It is said before the pause, and seems to last beyond it.
        assert_eq!(moved(1.2, 3.7), (1.2, 2.0));
        // Nobody was heard nearby.
        assert_eq!(moved(6.0, 6.4), (6.0, 6.4));
        assert_eq!(moved(0.1, 0.4), (0.1, 0.4));
    }

    #[test]
    fn words_follow_each_other() {
        let word = |start: f64, end: f64| Word {
            text: "w".into(),
            start,
            end,
        };
        let mut words = [
            word(0.0, 0.6),
            word(0.5, 0.8),
            word(0.4, 1.0),
            word(1.2, 1.3),
            word(2.0, 1.9),
        ];
        in_order(&mut words);
        let spans: Vec<Span> = words.iter().map(|w| (w.start, w.end)).collect();
        assert_eq!(
            spans,
            [(0.0, 0.5), (0.5, 0.5), (0.5, 1.2), (1.2, 1.3), (2.0, 2.0)]
        );
    }

    #[test]
    fn parts_cover_the_whole_video_and_the_rest_is_a_short_last_part() {
        close(
            &split(145.0, 60.0, None),
            &[(0.0, 60.0), (60.0, 120.0), (120.0, 145.0)],
        );
        // Exactly divisible, or off by container rounding: no empty part.
        assert_eq!(split(120.0, 60.0, Some(30.0)).len(), 2);
        assert_eq!(split(120.01, 60.0, Some(30.0)).len(), 2);
        assert_eq!(split(20.0, 60.0, Some(30.0)), vec![(0.0, 20.0)]);
        // Frame 1800 starts at 60 s; the edge lies just before it.
        let parts = split(145.0, 60.0, Some(30.0));
        assert!(parts[0].1 < 60.0 && parts[0].1 > 1799.0 / 30.0);
        assert!(parts.windows(2).all(|p| p[0].1 == p[1].0));
    }

    #[test]
    fn a_word_across_an_edge_appears_once() {
        let words = [Word {
            text: "edge".into(),
            start: 9.8,
            end: 10.1,
        }];
        assert_eq!(words_within(&words, (0.0, 10.0)).len(), 1);
        assert!(words_within(&words, (10.0, 20.0)).is_empty());
    }

    #[test]
    fn a_word_goes_to_the_part_nearest_to_it() {
        // As found by looking at every part of the video.
        let nearest = |word: &Word, kept: &[Span]| {
            let shared = |(from, to): &Span| word.end.min(*to) - word.start.max(*from);
            let most = kept.iter().map(shared).fold(f64::MIN, f64::max);
            let part = kept.iter().position(|span| shared(span) == most)?;
            (most > -WORD_DRIFT).then_some(part)
        };
        let kept: Vec<Span> = (0..40)
            .map(|i| f64::from(i) * 3.0 + f64::from(i % 5) * 0.2)
            .map(|from| (from, from + 1.0 + from % 1.5))
            .collect();
        for i in 0..1_300 {
            let start = f64::from(i) * 0.1;
            for long in [0.0, 0.3, 4.0] {
                let word = Word {
                    text: "a".into(),
                    start,
                    end: start + long,
                };
                let part = nearest(&word, &kept);
                let placed = place(std::slice::from_ref(&word), &kept);
                assert_eq!(placed.len(), usize::from(part.is_some()), "{word:?}");
                if let (Some(part), Some(placed)) = (part, placed.first()) {
                    let begins = length(&kept[..part]);
                    let ends = begins + (kept[part].1 - kept[part].0);
                    let inside = begins - 1e-9..=ends + 1e-9;
                    assert!(
                        inside.contains(&placed.start) && inside.contains(&placed.end),
                        "{word:?} {placed:?} {part}"
                    );
                }
            }
        }
        assert!(place(&[], &kept).is_empty());
    }

    #[test]
    fn words_move_with_their_part_and_only_distant_ones_disappear() {
        let word = |text: &str, start, end| Word {
            text: text.into(),
            start,
            end,
        };
        let kept = [(1.0, 3.0), (6.0, 8.0)];
        let words = [
            word("a", 1.5, 2.0),
            word("ghost", 4.2, 4.8),
            word("early", 5.4, 5.8),
            word("b", 5.8, 6.6),
            word("stretched", 7.5, 12.0),
            word("late", 8.1, 8.5),
        ];
        let placed = place(&words, &kept);
        let shown: Vec<_> = placed
            .iter()
            .map(|w| (w.text.as_str(), w.start, w.end))
            .collect();
        let expected = [
            ("a", 0.5, 1.0),
            ("early", 2.0, 2.0),
            ("b", 2.0, 2.6),
            ("stretched", 3.5, 4.0),
            ("late", 3.8, 4.0),
        ];
        assert_eq!(shown.len(), expected.len(), "{shown:?}");
        for (got, want) in shown.iter().zip(&expected) {
            assert_eq!(got.0, want.0);
            assert!((got.1 - want.1).abs() < 1e-9 && (got.2 - want.2).abs() < 1e-9);
        }
        assert_eq!(length(&kept), 4.0);
    }
}
