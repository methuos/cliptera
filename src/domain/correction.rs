//! Subtitles checked by hand: the transcript in lines, and the times of the
//! words typed in place of the ones heard. Pure text and arithmetic.

use std::ops::Range;

use super::auto_edit::{Span, Word};
use super::captions;
use super::transcript::plain;

/// A typed word fills a pause only if the pause leaves it this long, in
/// seconds; otherwise it shares the time of the word beside it.
const SHORTEST: f64 = 0.12;

/// One line of the subtitle list.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// From its first word to its last, in source time.
    pub span: Span,
    /// The words as they were heard.
    pub heard: Vec<Word>,
    /// What was typed in their place.
    pub typed: Option<String>,
}

impl Line {
    /// What it says now.
    pub fn text(&self) -> String {
        match &self.typed {
            Some(text) => text.clone(),
            None => spoken(&self.heard),
        }
    }

    /// Its words now, in source time.
    pub fn words(&self) -> Vec<Word> {
        let Some(text) = &self.typed else {
            return self.heard.clone();
        };
        let mut words = retime(&self.heard, self.span, text);
        // Typed over a line of the real words, it still ends a caption.
        let ends_line = self
            .heard
            .last()
            .is_some_and(|w| captions::ends_line(&w.text));
        if let (true, Some(last)) = (ends_line, words.last_mut()) {
            last.text.push(captions::LINE_END);
        }
        words
    }
}

fn spoken(words: &[Word]) -> String {
    let words: Vec<&str> = words
        .iter()
        .flat_map(|w| w.text.split_whitespace())
        .collect();
    words.join(" ")
}

/// The transcript in lines short enough to check at a glance, each ending
/// where the speaker pauses or a sentence ends.
pub fn lines(words: &[Word]) -> Vec<Line> {
    captions::lines(words)
        .into_iter()
        .filter_map(|line| {
            let (first, last) = (line.first()?, line.last()?);
            Some(Line {
                span: (first.start, last.end.max(first.start)),
                heard: line.to_vec(),
                typed: None,
            })
        })
        .collect()
}

/// Every word, as heard or as corrected.
pub fn words(lines: &[Line]) -> Vec<Word> {
    lines.iter().flat_map(Line::words).collect()
}

/// Puts `text` in place of line `index`; typing back what was heard undoes
/// the correction. Whether anything changed.
pub fn correct(lines: &mut [Line], index: usize, text: &str) -> bool {
    let Some(line) = lines.get_mut(index) else {
        return false;
    };
    let heard = spoken(&line.heard);
    let typed = text
        .split_whitespace()
        .ne(heard.split_whitespace())
        .then(|| text.to_owned());
    if line.typed == typed {
        return false;
    }
    line.typed = typed;
    true
}

/// The words really said — the lyrics or the script — timed by the voice.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Timed {
    /// Every one of them, in order, with when it is said.
    pub words: Vec<Word>,
    /// How many were heard just as they are written.
    pub found: usize,
    /// How many come before the first word heard or after the last one.
    pub outside: usize,
}

/// Beyond this many pairs of a heard and a pasted word, matching them would
/// take too long and too much memory (an hour of speech is about 80 million):
/// the words are then spread over the voice.
const MOST_PAIRS: usize = 150_000_000;

/// A word's usual length, in seconds, for words said before the first one
/// heard or after the last.
const USUAL: f64 = 0.4;

/// The words of `text` — every one, in its order — timed by the `heard` ones
/// of the video, which lasts `span`. Each pasted word is matched with the
/// heard ones across the whole video: one heard as written, or misheard in
/// its place, is said when that one was; the others share the time around
/// them, the way a line corrected by hand does. Without a word to go by,
/// they are spread over the voice; with nothing heard, over the video. Each
/// line of the text ends a caption.
pub fn timed(heard: &[Word], text: &str, span: Span) -> Timed {
    let mut pasted = Vec::new();
    let mut ends = Vec::new();
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        ends.extend((1..=words.len()).map(|n| n == words.len()));
        pasted.extend(words);
    }
    let mut real = time(heard, &pasted, span);
    for (word, end) in real.words.iter_mut().zip(ends) {
        if end {
            word.text.push(captions::LINE_END);
        }
    }
    real
}

fn time(heard: &[Word], pasted: &[&str], span: Span) -> Timed {
    if pasted.is_empty() {
        return Timed::default();
    }
    if heard.is_empty() {
        return Timed {
            words: spread(pasted, span),
            found: 0,
            outside: pasted.len(),
        };
    }
    if heard.len().saturating_mul(pasted.len()) > MOST_PAIRS {
        return Timed {
            words: over_voice(pasted, heard),
            ..Timed::default()
        };
    }
    let heard_plain: Vec<String> = heard.iter().map(|word| plain(&word.text)).collect();
    let pasted_plain: Vec<String> = pasted.iter().map(|word| plain(word)).collect();
    let numbers = numbered(&heard_plain, &pasted_plain);
    // When each pasted word is said, where a heard word tells. One heard as
    // several ("Matthew O's" for "Methuos") is matched with the last of them
    // and said from the first: heard words the text doesn't have, said right
    // after the word before it, belong to the next.
    let mut said: Vec<Option<Span>> = vec![None; pasted.len()];
    let mut found = 0;
    // Where such words began, and where the last word heard ended.
    let mut extra: Option<f64> = None;
    let mut after_pair = false;
    let mut until = f64::NEG_INFINITY;
    for step in align(&numbers) {
        match step {
            Step::Pair(i, j) => {
                let word = &heard[i];
                let start = match extra {
                    Some(start) if word.start - until <= captions::PAUSE => start,
                    _ => word.start,
                };
                said[j] = Some((start, word.end));
                found += usize::from(numbers.0[i] == numbers.1[j]);
                (extra, after_pair, until) = (None, true, word.end);
            }
            Step::Unsaid(i) => {
                let word = &heard[i];
                if after_pair && word.start - until <= captions::PAUSE {
                    extra.get_or_insert(word.start);
                } else {
                    (extra, after_pair) = (None, false);
                }
                until = word.end;
            }
            Step::Missed(_) => (extra, after_pair) = (None, false),
        }
    }
    let known: Vec<usize> = (0..pasted.len()).filter(|&j| said[j].is_some()).collect();
    // Hardly a word heard as written: nothing to go by but the voice.
    let anchored = found * 10 >= pasted.len().min(heard.len());
    let (true, Some(&first), Some(&last)) = (anchored, known.first(), known.last()) else {
        return Timed {
            words: over_voice(pasted, heard),
            found,
            outside: 0,
        };
    };
    // The voice, from the first word heard to the last.
    let voice = (heard[0].start, heard[heard.len() - 1].end);

    let mut words: Vec<Word> = Vec::with_capacity(pasted.len());
    // Said before the first word matched: over the voice before it, or just
    // before it; with it when there is no room.
    let from = said[first].unwrap().0;
    let before = &pasted[..first];
    let lead = (from - USUAL * before.len() as f64)
        .min(voice.0)
        .max(span.0)
        .min(from);
    let mut opening = 0;
    if !before.is_empty() && from - lead >= SHORTEST * before.len() as f64 {
        words.extend(spread(before, (lead, from)));
        opening = first;
    }
    // Each word matched, and those said after it, before the next one.
    for (index, &j) in known.iter().enumerate() {
        let (mut start, end) = said[j].unwrap();
        let mut own = j;
        if index == 0 && opening < first {
            (start, own) = (lead, opening);
        }
        let until = known.get(index + 1).copied();
        let stop = until.unwrap_or(pasted.len());
        let after = &pasted[j + 1..stop];
        if after.is_empty() {
            words.extend(spread(&pasted[own..=j], (start, end)));
            continue;
        }
        let room = match until {
            Some(k) => said[k].unwrap().0,
            // Said after the last word matched: over the voice after it, or
            // just after it.
            None => (end + USUAL * after.len() as f64)
                .max(voice.1)
                .min(span.1.max(end)),
        };
        if room - end >= SHORTEST * after.len() as f64 {
            words.extend(spread(&pasted[own..=j], (start, end)));
            words.extend(spread(after, (end, room)));
        } else {
            words.extend(spread(&pasted[own..stop], (start, room.max(end))));
        }
    }
    Timed {
        words,
        found,
        outside: first + (pasted.len() - 1 - last),
    }
}

/// Words spread over the time the heard ones are said in, by length,
/// leaving the pauses between them out.
fn over_voice(texts: &[&str], heard: &[Word]) -> Vec<Word> {
    let voice: f64 = heard.iter().map(|w| (w.end - w.start).max(0.0)).sum();
    let (first, last) = (heard[0].start, heard[heard.len() - 1].end);
    if voice <= 0.0 {
        return spread(texts, (first, last.max(first)));
    }
    // The moment `share` of the voice has been heard.
    let at = |share: f64| {
        let mut left = share * voice;
        for word in heard {
            let long = (word.end - word.start).max(0.0);
            if left <= long {
                return word.start + left;
            }
            left -= long;
        }
        last
    };
    let weight = |text: &str| text.chars().count() as f64 + 1.0;
    let total: f64 = texts.iter().map(|t| weight(t)).sum();
    let mut done = 0.0;
    texts
        .iter()
        .map(|text| {
            let start = at(done / total);
            done += weight(text);
            Word {
                text: (*text).to_owned(),
                start,
                end: at(done / total),
            }
        })
        .collect()
}

/// One step of matching pasted words with heard ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Heard word `i` was pasted word `j`, as written or misheard.
    Pair(usize, usize),
    /// Heard word `i` isn't in the text.
    Unsaid(usize),
    /// Pasted word `j` wasn't heard.
    Missed(usize),
}

// What a step is worth, in tenths: a word heard as written pulls the
// matching into place. A run of unheard pasted words costs little more than
// one, so that a verse the video skips is passed over rather than forced
// onto the next words heard.
const SAME: i32 = 30;
const OTHER: i32 = -10;
const UNSAID: i32 = -10;
const MISSED: i32 = -30;
const MISSED_MORE: i32 = -1;

/// The heard and the pasted words as numbers, the same for the same word,
/// so that comparing them is quick. A word of no letters matches nothing.
fn numbered<'a>(heard: &'a [String], pasted: &'a [String]) -> (Vec<u32>, Vec<u32>) {
    let mut seen: std::collections::HashMap<&'a str, u32> = std::collections::HashMap::new();
    let mut number = |word: &'a String, nothing: u32| {
        if word.is_empty() {
            return nothing;
        }
        let next = seen.len() as u32;
        *seen.entry(word.as_str()).or_insert(next)
    };
    let heard = heard.iter().map(|word| number(word, u32::MAX)).collect();
    let pasted = pasted
        .iter()
        .map(|word| number(word, u32::MAX - 1))
        .collect();
    (heard, pasted)
}

/// The best match of every heard word with the pasted ones, in order. The
/// text may begin before and end after what the video has, for free.
fn align((heard, pasted): &(Vec<u32>, Vec<u32>)) -> Vec<Step> {
    const PAIR: u8 = 0;
    const UNSAID_STEP: u8 = 1;
    const MISSED_STEP: u8 = 2;
    const NONE: i32 = i32::MIN / 4;
    let (n, m) = (heard.len(), pasted.len());
    // For each pair of words (i ≥ 1, j ≥ 1): the best kind of step ending
    // there (bits 0–1), and the step before a missed word (bits 2–3).
    let mut way = vec![0_u8; n * m];
    // Best scores of the row before; any number of pasted words may come
    // before the first heard one.
    let mut above = vec![0_i32; m + 1];
    let mut best = vec![0_i32; m + 1];
    let mut pair = vec![NONE; m + 1];
    let mut unsaid = vec![NONE; m + 1];
    let mut missed = vec![NONE; m + 1];
    for i in 1..=n {
        best[0] = UNSAID * i as i32;
        (pair[0], unsaid[0], missed[0]) = (NONE, best[0], NONE);
        for j in 1..=m {
            let worth = if heard[i - 1] == pasted[j - 1] {
                SAME
            } else {
                OTHER
            };
            pair[j] = above[j - 1] + worth;
            unsaid[j] = above[j] + UNSAID;
            let (from, score) = [
                (MISSED_STEP, missed[j - 1] + MISSED_MORE),
                (PAIR, pair[j - 1] + MISSED),
                (UNSAID_STEP, unsaid[j - 1] + MISSED),
            ]
            .into_iter()
            .fold((MISSED_STEP, NONE), |kept, next| {
                if next.1 > kept.1 {
                    next
                } else {
                    kept
                }
            });
            missed[j] = score;
            let (step, score) = [
                (PAIR, pair[j]),
                (UNSAID_STEP, unsaid[j]),
                (MISSED_STEP, missed[j]),
            ]
            .into_iter()
            .fold(
                (PAIR, NONE),
                |kept, next| if next.1 > kept.1 { next } else { kept },
            );
            best[j] = score;
            way[(i - 1) * m + (j - 1)] = step | from << 2;
        }
        std::mem::swap(&mut above, &mut best);
    }
    // Any number of pasted words may come after the last heard one. Of two
    // as good, the end that uses more of the text: a misheard last word is
    // the pasted one after it rather than a word the text doesn't have.
    let mut j = (0..=m).fold(0, |kept, j| if above[j] >= above[kept] { j } else { kept });
    let mut i = n;
    let best_step = |i: usize, j: usize| {
        if j == 0 {
            UNSAID_STEP
        } else {
            way[(i - 1) * m + (j - 1)] & 3
        }
    };
    let mut step = if i > 0 { best_step(i, j) } else { PAIR };
    let mut steps = Vec::with_capacity(n + m);
    while i > 0 {
        if j == 0 {
            steps.push(Step::Unsaid(i - 1));
            i -= 1;
            continue;
        }
        match step {
            PAIR => {
                steps.push(Step::Pair(i - 1, j - 1));
                (i, j) = (i - 1, j - 1);
            }
            UNSAID_STEP => {
                steps.push(Step::Unsaid(i - 1));
                i -= 1;
            }
            _ => {
                steps.push(Step::Missed(j - 1));
                step = way[(i - 1) * m + (j - 1)] >> 2;
                j -= 1;
                continue;
            }
        }
        if i > 0 {
            step = best_step(i, j);
        }
    }
    steps.reverse();
    steps
}

/// The words of `text`, typed in place of `heard`, which were said within
/// `span`. Words still there keep their times; the others share the time of
/// the words they replace, or of the pause they fill, by length.
pub fn retime(heard: &[Word], span: Span, text: &str) -> Vec<Word> {
    let typed: Vec<&str> = text.split_whitespace().collect();
    if typed.len() == heard.len() {
        // Misheard words: each keeps the time it was said at.
        return same_times(heard, &typed);
    }
    if heard.is_empty() {
        return spread(&typed, span);
    }
    let mut words = Vec::with_capacity(typed.len());
    for block in blocks(heard, &typed, span) {
        let texts = &typed[block.typed.clone()];
        let stood_for = &heard[block.heard.clone()];
        if stood_for.len() == texts.len() {
            words.extend(same_times(stood_for, texts));
        } else {
            words.extend(spread(texts, block.time(heard, span)));
        }
    }
    words
}

fn same_times(heard: &[Word], typed: &[&str]) -> Vec<Word> {
    heard
        .iter()
        .zip(typed)
        .map(|(word, text)| Word {
            text: (*text).to_owned(),
            start: word.start,
            end: word.end,
        })
        .collect()
}

/// Words one after the other over `(from, to)`, each as long as its share of
/// the letters.
fn spread(texts: &[&str], (from, to): Span) -> Vec<Word> {
    let to = to.max(from);
    let weight = |text: &str| text.chars().count() as f64 + 1.0;
    let total: f64 = texts.iter().map(|t| weight(t)).sum();
    let mut done = 0.0;
    texts
        .iter()
        .map(|text| {
            let start = from + (to - from) * done / total;
            done += weight(text);
            // The last one ends just when the time does.
            let end = match done < total {
                true => from + (to - from) * done / total,
                false => to,
            };
            Word {
                text: (*text).to_owned(),
                start,
                end,
            }
        })
        .collect()
}

/// Typed words and the heard ones they stand for.
#[derive(Debug, Clone, PartialEq)]
struct Block {
    heard: Range<usize>,
    typed: Range<usize>,
}

impl Block {
    /// When its words are said: those it stands for, or the pause it fills.
    fn time(&self, heard: &[Word], span: Span) -> Span {
        match (heard.get(self.heard.start), self.heard.is_empty()) {
            (Some(first), false) => (first.start, heard[self.heard.end - 1].end),
            _ => {
                let before = self.heard.start.checked_sub(1).map(|i| heard[i].end);
                let after = heard.get(self.heard.start).map(|w| w.start);
                (before.unwrap_or(span.0), after.unwrap_or(span.1))
            }
        }
    }
}

/// The fewest changes that turn the heard words into the typed ones: each kept
/// word is a block of its own, and the changes between them another.
fn blocks(heard: &[Word], typed: &[&str], span: Span) -> Vec<Block> {
    let (n, m) = (heard.len(), typed.len());
    let heard_plain: Vec<String> = heard.iter().map(|w| plain(&w.text)).collect();
    let typed_plain: Vec<String> = typed.iter().map(|t| plain(t)).collect();
    let same = |i: usize, j: usize| heard_plain[i] == typed_plain[j];
    // fewest[i][j]: changes turning heard[i..] into typed[j..].
    let mut fewest = vec![vec![0_usize; m + 1]; n + 1];
    for i in (0..=n).rev() {
        for j in (0..=m).rev() {
            fewest[i][j] = if i == n {
                m - j
            } else if j == m {
                n - i
            } else {
                (fewest[i + 1][j + 1] + usize::from(!same(i, j)))
                    .min(fewest[i + 1][j] + 1)
                    .min(fewest[i][j + 1] + 1)
            };
        }
    }

    let mut found = Vec::new();
    let mut change: Option<Block> = None;
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && same(i, j) && fewest[i][j] == fewest[i + 1][j + 1] {
            found.extend(change.take());
            found.push(Block {
                heard: i..i + 1,
                typed: j..j + 1,
            });
            i += 1;
            j += 1;
            continue;
        }
        let block = change.get_or_insert(Block {
            heard: i..i,
            typed: j..j,
        });
        if i < n && j < m && fewest[i][j] == fewest[i + 1][j + 1] + 1 {
            i += 1;
            j += 1;
        } else if i < n && fewest[i][j] == fewest[i + 1][j] + 1 {
            i += 1;
        } else {
            j += 1;
        }
        block.heard.end = i;
        block.typed.end = j;
    }
    found.extend(change);

    // Words typed where nothing was heard, with no pause long enough for
    // them, join the block before them, or else the one after.
    let mut joined: Vec<Block> = Vec::with_capacity(found.len());
    let mut waiting: Option<usize> = None;
    for mut block in found {
        if let Some(start) = waiting.take() {
            block.typed.start = start;
        }
        let (from, to) = block.time(heard, span);
        let room = block.heard.is_empty() && to - from < SHORTEST * block.typed.len() as f64;
        if room {
            match joined.last_mut() {
                Some(before) => before.typed.end = block.typed.end,
                None => waiting = Some(block.typed.start),
            }
            continue;
        }
        joined.push(block);
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, start: f64, end: f64) -> Word {
        Word {
            text: text.into(),
            start,
            end,
        }
    }

    /// Words 0.4 s long, 0.1 s apart, from `at`.
    fn said(text: &str, at: f64) -> Vec<Word> {
        text.split_whitespace()
            .enumerate()
            .map(|(i, t)| word(t, at + i as f64 * 0.5, at + i as f64 * 0.5 + 0.4))
            .collect()
    }

    fn texts(words: &[Word]) -> Vec<&str> {
        words.iter().map(|w| w.text.as_str()).collect()
    }

    fn times(words: &[Word]) -> Vec<(f64, f64)> {
        words.iter().map(|w| (w.start, w.end)).collect()
    }

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
    }

    #[test]
    fn lines_end_at_pauses_and_hold_every_word() {
        let mut heard = said("put your loving hands out baby.", 0.0);
        heard.extend(said("come back in", 5.0));
        let found = lines(&heard);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].text(), "put your loving hands out baby.");
        assert_eq!(found[1].span, (5.0, 6.4));
        assert_eq!(words(&found), heard);
    }

    #[test]
    fn misheard_words_keep_their_times() {
        let mut found = lines(&said("come back in", 1.0));
        assert!(correct(&mut found, 0, "'Cause I'm begging"));
        let fixed = words(&found);
        assert_eq!(texts(&fixed), ["'Cause", "I'm", "begging"]);
        assert_eq!(times(&fixed), times(&said("come back in", 1.0)));
        assert_eq!(found[0].text(), "'Cause I'm begging");
    }

    #[test]
    fn a_missed_word_shares_the_time_of_the_word_beside_it() {
        let heard = said("I'm begging you", 0.0);
        let fixed = retime(&heard, (0.0, 1.4), "I'm begging, begging you");
        assert_eq!(texts(&fixed), ["I'm", "begging,", "begging", "you"]);
        // The words still there keep their times.
        assert!(close((fixed[0].start, fixed[0].end), (0.0, 0.4)));
        assert!(close((fixed[3].start, fixed[3].end), (1.0, 1.4)));
        // "begging" was said once as far as the recogniser knows: both share it.
        assert!(close((fixed[1].start, fixed[2].end), (0.5, 0.9)));
        assert!((fixed[1].end - fixed[2].start).abs() < 1e-9);
        assert!(fixed[1].end > 0.5 && fixed[1].end < 0.9);
    }

    #[test]
    fn a_missed_word_fills_the_pause_it_was_said_in() {
        let heard = [word("so", 0.0, 0.3), word("go", 1.0, 1.3)];
        let fixed = retime(&heard, (0.0, 1.3), "so let me go");
        assert_eq!(texts(&fixed), ["so", "let", "me", "go"]);
        assert!(close((fixed[0].start, fixed[0].end), (0.0, 0.3)));
        assert!(close((fixed[1].start, fixed[2].end), (0.3, 1.0)));
        assert!(close((fixed[3].start, fixed[3].end), (1.0, 1.3)));
    }

    #[test]
    fn words_taken_out_leave_the_others_where_they_were() {
        let heard = said("I I walked away", 0.0);
        let fixed = retime(&heard, (0.0, 1.9), "I walked away");
        assert_eq!(texts(&fixed), ["I", "walked", "away"]);
        assert_eq!(times(&fixed), [(0.0, 0.4), (1.0, 1.4), (1.5, 1.9)]);
    }

    #[test]
    fn a_line_typed_anew_is_spread_over_its_time() {
        let heard = said("come back in", 0.0);
        let fixed = retime(&heard, (0.0, 1.4), "but I planted that seed");
        assert_eq!(fixed.len(), 5);
        assert!(close((fixed[0].start, fixed[4].end), (0.0, 1.4)));
        for pair in fixed.windows(2) {
            assert!((pair[0].end - pair[1].start).abs() < 1e-9);
        }
        // Longer words last longer.
        assert!(fixed[2].end - fixed[2].start > fixed[1].end - fixed[1].start);
    }

    #[test]
    fn punctuation_and_arabic_spelling_do_not_make_a_word_new() {
        let heard = [
            word("أنا", 0.0, 0.4),
            word("رايح", 0.5, 0.9),
            word("begging,", 1.0, 1.4),
        ];
        let fixed = retime(&heard, (0.0, 1.4), "انا رايح عالبيت begging");
        assert_eq!(texts(&fixed), ["انا", "رايح", "عالبيت", "begging"]);
        assert!(close((fixed[0].start, fixed[0].end), (0.0, 0.4)));
        assert!(close((fixed[3].start, fixed[3].end), (1.0, 1.4)));
    }

    #[test]
    fn clearing_a_line_removes_it_and_typing_back_what_was_heard_undoes_it() {
        let mut found = lines(&said("come back in", 0.0));
        assert!(correct(&mut found, 0, "  "));
        assert!(found[0].words().is_empty());
        assert!(correct(&mut found, 0, "come back"));
        assert_eq!(texts(&found[0].words()), ["come", "back"]);
        assert!(correct(&mut found, 0, "come back in"));
        assert_eq!(found[0].typed, None);
        // The same words, spaced differently, change nothing.
        assert!(!correct(&mut found, 0, "come  back in "));
        assert!(!correct(&mut found, 9, "anything"));
    }

    fn heard_in(said_lines: &[(&str, f64)]) -> Vec<Word> {
        said_lines
            .iter()
            .flat_map(|(text, at)| said(text, *at))
            .collect()
    }

    /// Times only ever go forward, and each word lasts a while.
    fn in_order(words: &[Word]) {
        for word in words {
            assert!(word.end >= word.start, "{word:?}");
        }
        for pair in words.windows(2) {
            assert!(pair[0].end <= pair[1].start + 1e-9, "{pair:?}");
        }
    }

    #[test]
    fn every_pasted_word_is_shown_and_misheard_ones_keep_their_times() {
        let heard = heard_in(&[
            ("put your loving hands out baby", 0.0),
            ("come back and", 5.0),
        ]);
        let real = timed(
            &heard,
            "Put your lovin' hands out, baby\nCome back in",
            (0.0, 10.0),
        );
        assert_eq!(
            texts(&real.words),
            ["Put", "your", "lovin'", "hands", "out,", "baby\n", "Come", "back", "in\n"]
        );
        assert_eq!(times(&real.words), times(&heard));
        assert_eq!((real.found, real.outside), (7, 0));
    }

    #[test]
    fn words_that_were_not_heard_are_still_shown_where_they_go() {
        let heard = heard_in(&[("I love you", 0.0), ("come back", 5.0)]);
        // Missed in the pause between two lines: they fill it.
        let real = timed(&heard, "I love you so much\ncome back", (0.0, 10.0));
        assert_eq!(
            texts(&real.words),
            ["I", "love", "you", "so", "much\n", "come", "back\n"]
        );
        in_order(&real.words);
        assert!(real.words[3].start >= 1.4 - 1e-9 && real.words[4].end <= 5.0 + 1e-9);
        // Missed where there is no pause: they share the time of the word before.
        let real = timed(
            &heard_in(&[("come back in", 0.0)]),
            "come right back in",
            (0.0, 10.0),
        );
        assert_eq!(texts(&real.words), ["come", "right", "back", "in\n"]);
        in_order(&real.words);
        assert!((real.words[2].start - 0.5).abs() < 1e-9);
        // Before the first word heard and after the last: just before and after.
        let real = timed(
            &heard_in(&[("come back", 2.0)]),
            "oh come back home",
            (0.0, 10.0),
        );
        assert_eq!(texts(&real.words), ["oh", "come", "back", "home\n"]);
        in_order(&real.words);
        assert!(real.words[0].start >= 1.5 && real.words[0].end <= 2.0 + 1e-9);
        assert!(real.words[3].start >= 2.9 - 1e-9 && real.words[3].end <= 3.4);
        assert_eq!(real.outside, 2);
    }

    #[test]
    fn a_text_nothing_of_which_was_heard_is_spread_over_the_voice() {
        let heard = heard_in(&[("mumble mumble", 1.0), ("mumble", 8.0)]);
        let real = timed(
            &heard,
            "the quick brown fox jumps over the lazy dog",
            (0.0, 10.0),
        );
        assert_eq!(real.words.len(), 9);
        assert_eq!(real.found, 0);
        in_order(&real.words);
        // Within the voice, not the long pause between.
        assert!(real.words[0].start >= 1.0 - 1e-9 && real.words[8].end <= 8.4 + 1e-9);
        for word in &real.words {
            let mid = (word.start + word.end) / 2.0;
            assert!(
                !(2.0..8.0).contains(&mid) || word.end - word.start > 5.0,
                "{word:?}"
            );
        }
        // Nothing heard at all: over the whole video.
        let real = timed(&[], "hello there", (0.0, 4.0));
        assert_eq!(texts(&real.words), ["hello", "there\n"]);
        assert!(close((real.words[0].start, real.words[1].end), (0.0, 4.0)));
        assert_eq!(timed(&heard, " \n ", (0.0, 4.0)), Timed::default());
    }

    #[test]
    fn a_word_heard_as_two_is_said_from_the_first() {
        let heard = [
            word("today", 5.93, 6.61),
            word("Matthew", 6.61, 6.77),
            word("O's", 6.77, 7.27),
            word("shows", 7.27, 7.85),
        ];
        let real = timed(&heard, "Today Methuos shows", (0.0, 10.0));
        assert_eq!(texts(&real.words), ["Today", "Methuos", "shows\n"]);
        assert_eq!(
            times(&real.words),
            [(5.93, 6.61), (6.61, 7.27), (7.27, 7.85)]
        );
        // Not over a pause, nor before the first word.
        let heard = [
            word("um", 0.0, 0.3),
            word("today", 1.0, 1.5),
            word("uh", 3.0, 3.2),
            word("shows", 3.3, 3.8),
        ];
        let real = timed(&heard, "Today shows", (0.0, 10.0));
        assert_eq!(times(&real.words), [(1.0, 1.5), (3.3, 3.8)]);
    }

    #[test]
    fn each_line_of_the_text_is_a_line_of_its_own() {
        // Said without a pause, two lines of a song still show apart.
        let heard = heard_in(&[("put your loving hands out baby come back in", 0.0)]);
        let real = timed(
            &heard,
            "Put your loving hands out baby\nCome back in",
            (0.0, 10.0),
        );
        let mut list = lines(&real.words);
        let shown: Vec<String> = list.iter().map(Line::text).collect();
        assert_eq!(shown, ["Put your loving hands out baby", "Come back in"]);
        // Typed over, a line still ends where it did.
        assert!(correct(&mut list, 0, "Put your loving hands out, baby"));
        let again: Vec<String> = lines(&words(&list)).iter().map(Line::text).collect();
        assert_eq!(again, ["Put your loving hands out, baby", "Come back in"]);
        // Never shown in a caption.
        let look = captions::CaptionLook::default();
        let ass = captions::ass(
            &words(&list),
            captions::CaptionStyle::Clean,
            look,
            (1920, 1080),
        );
        assert!(ass.unwrap().contains("Put your loving hands out, baby\n"));
    }

    #[test]
    fn arabic_spelling_and_punctuation_still_match() {
        let heard = [
            word("أنا", 0.0, 0.4),
            word("رايح", 0.5, 0.9),
            word("عالبيت", 1.0, 1.4),
        ];
        let real = timed(&heard, "انا رايح، عالبيت!", (0.0, 2.0));
        assert_eq!(real.found, 3);
        assert_eq!(texts(&real.words), ["انا", "رايح،", "عالبيت!\n"]);
        assert_eq!(times(&real.words), times(&heard));
    }

    #[test]
    fn long_texts_and_skipped_verses_keep_every_word_in_order() {
        let heard = heard_in(&[("one two three four", 0.0), ("five six seven eight", 5.0)]);
        let verse = "a b c d e f g h i j k l m n o p q r s t u v w x y";
        let text = format!("one two three four\n{verse}\nfive six seven eight");
        let real = timed(&heard, &text, (0.0, 10.0));
        assert_eq!(real.words.len(), 33);
        in_order(&real.words);
        // The words heard keep their times.
        assert!(close((real.words[0].start, real.words[0].end), (0.0, 0.4)));
        assert!(close(
            (real.words[32].start, real.words[32].end),
            (6.5, 6.9)
        ));
    }

    #[test]
    fn corrected_words_stay_in_order_and_within_their_line() {
        let mut heard = said("one two three four", 0.0);
        heard.extend(said("five six", 4.0));
        let mut found = lines(&heard);
        correct(&mut found, 0, "a b c d e f g");
        correct(&mut found, 1, "h");
        let fixed = words(&found);
        assert_eq!(fixed.len(), 8);
        for pair in fixed.windows(2) {
            assert!(pair[0].start <= pair[1].start && pair[0].end <= pair[1].start + 1e-9);
        }
        assert!(fixed[..7]
            .iter()
            .all(|w| w.start >= 0.0 && w.end <= 1.9 + 1e-9));
        assert!(close((fixed[7].start, fixed[7].end), (4.0, 4.9)));
    }
}
