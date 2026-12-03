//! From what a speech recogniser wrote to what was said: text it describes,
//! repeats or makes up is taken out. Pure text and arithmetic.

use super::auto_edit::{Span, Word};
use super::SubtitleLanguage;

/// One stretch of recognised text.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Heard {
    pub words: Vec<Word>,
    /// How sure the recogniser is of each of its tokens, `0..=1`.
    pub confidence: Vec<f64>,
}

impl Heard {
    fn text(&self) -> String {
        let words: Vec<&str> = self.words.iter().map(|w| w.text.as_str()).collect();
        words.join(" ")
    }

    fn mean(&self) -> f64 {
        self.confidence.iter().sum::<f64>() / self.confidence.len().max(1) as f64
    }
}

/// Credits that recognisers learnt from subtitle files. Nobody says them.
const NEVER_SAID: &[&str] = &[
    "نانسي قنقر",
    "ترجمه وتدقيق",
    "المترجم للقناه",
    "ترجمه موقع",
    "amara org",
    "castingwords",
    "mooji org",
    "subtitles by",
    "subtitled by",
    "captions by",
    "transcribed by",
    "transcription by",
];

/// Said at the end of videos, and made up over noise and music.
const OFTEN_MADE_UP: &[&str] = &[
    "اشتركوا في القناه",
    "اشترك في القناه",
    "لا تنسوا الاشتراك في القناه",
    "شكرا على المشاهده",
    "شكرا للمشاهده",
    "شكرا لكم",
    "شكرا",
    "الى اللقاء",
    "thank you for watching",
    "thanks for watching",
    "thank you",
    "please subscribe",
    "see you next time",
    "see you in the next video",
    "bye",
    "you",
];

/// A language that was recognised, and how certain that is, `0..=1`.
pub type Detected = (SubtitleLanguage, f64);

/// The language most of a video is in, and the one each piece is in: the main
/// one unless the other is clearly spoken there. `None` if neither is.
pub fn languages(
    pieces: &[Span],
    detected: &[Option<Detected>],
) -> Option<(SubtitleLanguage, Vec<SubtitleLanguage>)> {
    /// A short exclamation says nothing.
    const LONG_ENOUGH: f64 = 2.5;
    const CERTAIN: f64 = 0.85;
    /// What goes on in the same language, in seconds of silence between.
    const CLOSE: f64 = 3.0;
    let spoken = |language: SubtitleLanguage| -> f64 {
        let there = pieces.iter().zip(detected);
        there
            .filter_map(|((from, to), found)| {
                let (_, certainty) = found.filter(|(found, _)| *found == language)?;
                Some((to - from) * certainty)
            })
            .sum()
    };
    let arabic = spoken(SubtitleLanguage::Arabic);
    let english = spoken(SubtitleLanguage::English);
    let main = if arabic == 0.0 && english == 0.0 {
        return None;
    } else if arabic >= english {
        SubtitleLanguage::Arabic
    } else {
        SubtitleLanguage::English
    };
    // Where it is clear.
    let clear: Vec<Option<SubtitleLanguage>> = pieces
        .iter()
        .zip(detected.iter().chain(std::iter::repeat(&None)))
        .map(|((from, to), found)| match found {
            Some((language, p)) if *p >= CERTAIN && to - from >= LONG_ENOUGH => Some(*language),
            _ => None,
        })
        .collect();
    // Elsewhere it goes on from close by, else it is the main one.
    let each = pieces.iter().enumerate().map(|(i, (from, to))| {
        if let Some(language) = clear[i] {
            return language;
        }
        let before = (0..i)
            .rev()
            .find_map(|j| clear[j].map(|language| (from - pieces[j].1, language)));
        let after = (i + 1..pieces.len())
            .find_map(|j| clear[j].map(|language| (pieces[j].0 - to, language)));
        [before, after]
            .into_iter()
            .flatten()
            .filter(|(gap, _)| *gap <= CLOSE)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(main, |(_, language)| language)
    });
    Some((main, each.collect()))
}

/// The words that were really said, in order.
pub fn said(heard: Vec<Heard>) -> Vec<Word> {
    let words = heard
        .into_iter()
        .filter(was_said)
        .flat_map(|line| line.words)
        .filter(|word| is_speech(&word.text))
        .collect();
    unloop(words)
}

fn is_speech(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric) && !text.contains(['[', ']', '♪', '♫'])
}

fn was_said(line: &Heard) -> bool {
    let text = line.text();
    // "[Music]", "(applause)", "♪ ..." describe sound, they aren't speech.
    if text.trim_start().starts_with(['[', '(', '♪', '♫', '*']) || !was_heard(&line.confidence)
    {
        return false;
    }
    let plain = plain(&text);
    if NEVER_SAID.iter().any(|credit| plain.contains(credit)) {
        return false;
    }
    !(OFTEN_MADE_UP.contains(&plain.as_str()) && line.mean() < 0.8)
}

/// Text the model made up over music or noise has very low confidence; what it
/// really hears, sung or spoken, is well above this.
pub fn was_heard(confidence: &[f64]) -> bool {
    let count = confidence.len() as f64;
    if confidence.is_empty() {
        return false;
    }
    let mean = confidence.iter().sum::<f64>() / count;
    let doubtful = confidence.iter().filter(|p| **p < 0.4).count() as f64 / count;
    mean >= 0.5 && (mean >= 0.62 || doubtful < 0.3)
}

/// Letters and digits only, in one spelling, for comparing.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let c = match c {
            // Vowel marks, and the stretching of a word.
            '\u{064b}'..='\u{065f}' | '\u{0670}' | 'ـ' => continue,
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            'ى' => 'ي',
            'ة' => 'ه',
            c if c.is_alphanumeric() => c,
            _ => ' ',
        };
        out.extend(c.to_lowercase());
    }
    let words: Vec<&str> = out.split_whitespace().collect();
    words.join(" ")
}

/// A recogniser that lost track repeats itself; people do so a few times at
/// most.
fn unloop(words: Vec<Word>) -> Vec<Word> {
    const LONGEST: usize = 12;
    let plain: Vec<String> = words.iter().map(|w| plain(&w.text)).collect();
    let mut keep = vec![true; words.len()];
    let mut i = 0;
    while i < words.len() {
        // The shortest phrase that is repeated here.
        let found = (1..=LONGEST).find_map(|n| {
            let times = repeats(&plain[i..], n);
            let (fine, broken) = match n {
                1 => (3, 8),
                2 => (3, 6),
                _ => (2, 4),
            };
            (times > fine).then_some((n, times, if times >= broken { 1 } else { fine }))
        });
        match found {
            Some((n, times, kept)) => {
                keep[i + n * kept..i + n * times].fill(false);
                i += n * times;
            }
            None => i += 1,
        }
    }
    let mut keep = keep.into_iter();
    words
        .into_iter()
        .filter(|_| keep.next().unwrap_or(true))
        .collect()
}

/// How often the first `n` words come in a row.
fn repeats(words: &[String], n: usize) -> usize {
    if words.len() < n {
        return 0;
    }
    words.chunks(n).take_while(|c| *c == &words[..n]).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, confidence: f64) -> Heard {
        let words: Vec<Word> = text
            .split(' ')
            .enumerate()
            .map(|(i, text)| Word {
                text: text.into(),
                start: i as f64,
                end: i as f64 + 0.5,
            })
            .collect();
        Heard {
            confidence: vec![confidence; words.len()],
            words,
        }
    }

    fn kept(lines: Vec<Heard>) -> String {
        let words = said(lines);
        let texts: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        texts.join(" ")
    }

    #[test]
    fn a_piece_is_in_the_main_language_unless_the_other_is_clear() {
        use SubtitleLanguage::{Arabic, English};
        let pieces = [
            (0.0, 25.0),
            (30.0, 50.0),
            (60.0, 80.0),
            (90.0, 92.0),
            (95.0, 99.0),
        ];
        let found = [
            Some((Arabic, 0.97)),
            // A language that isn't known here.
            None,
            Some((English, 0.95)),
            // "Okay, let's go!"
            Some((English, 0.99)),
            Some((English, 0.6)),
        ];
        assert_eq!(
            languages(&pieces, &found),
            Some((Arabic, vec![Arabic, Arabic, English, Arabic, Arabic]))
        );
        assert_eq!(
            languages(&pieces[..2], &[Some((English, 0.3)), None]),
            Some((English, vec![English, English]))
        );
        assert_eq!(languages(&pieces, &[None; 5]), None);
    }

    #[test]
    fn what_is_unclear_goes_on_in_the_language_said_close_by() {
        use SubtitleLanguage::{Arabic, English};
        let pieces = [
            (0.0, 20.0),
            // English begins.
            (21.0, 27.0),
            // "... adding more facts."
            (27.3, 29.0),
            (35.0, 40.0),
            // Arabic again, after a moment.
            (40.5, 42.0),
            (42.3, 50.0),
        ];
        let found = [
            Some((Arabic, 0.98)),
            Some((English, 0.97)),
            Some((Arabic, 0.6)),
            Some((Arabic, 0.95)),
            Some((English, 0.99)),
            Some((Arabic, 0.9)),
        ];
        assert_eq!(
            languages(&pieces, &found),
            Some((
                Arabic,
                vec![Arabic, English, English, Arabic, Arabic, Arabic]
            ))
        );
    }

    #[test]
    fn credits_and_descriptions_are_never_subtitled() {
        for made_up in [
            "ترجمة نانسي قنقر",
            "Subtitles by the Amara.org community",
            "[Music]",
            "(تصفيق)",
            "♪ la la ♪",
        ] {
            assert_eq!(kept(vec![line(made_up, 0.97)]), "", "{made_up}");
        }
        assert_eq!(
            kept(vec![line("♪ ok", 0.9), line("real words", 0.9)]),
            "real words"
        );
    }

    #[test]
    fn farewells_are_believed_only_when_heard_clearly() {
        assert_eq!(kept(vec![line("اشتركوا في القناة", 0.6)]), "");
        assert_eq!(kept(vec![line("Thanks for watching!", 0.7)]), "");
        assert_eq!(
            kept(vec![line("Thanks for watching!", 0.95)]),
            "Thanks for watching!"
        );
        // Part of a sentence is something else.
        assert_eq!(
            kept(vec![line("thank you for watching my brother play", 0.7)]),
            "thank you for watching my brother play"
        );
    }

    #[test]
    fn invented_text_is_told_from_real_words_by_confidence() {
        // Measured on music: "The End", "Down, back in", "Push your lamin'…".
        assert!(!was_heard(&[0.02, 0.05]));
        assert!(!was_heard(&[0.23, 0.16, 0.29, 0.81]));
        assert!(!was_heard(&[
            0.23, 0.94, 0.14, 0.11, 0.75, 0.53, 0.78, 0.78, 0.93
        ]));
        assert!(!was_heard(&[]));
        // Measured on singing and on Egyptian Arabic speech.
        assert!(was_heard(&[0.33, 0.99, 0.94, 0.56, 0.54, 0.95, 0.63, 0.99]));
        assert!(was_heard(&[
            0.73, 0.33, 0.64, 0.49, 0.75, 0.82, 0.8, 0.41, 0.7
        ]));
    }

    #[test]
    fn a_recogniser_that_lost_track_is_cut_short() {
        let phrase = "أتعرف أكثر عن حضرتك";
        let looped = [phrase; 12].join(" ");
        assert_eq!(kept(vec![line(&looped, 0.9)]), phrase);
        // Across lines as well, whatever their punctuation.
        let lines = vec![line("so good,", 0.9); 7];
        assert_eq!(kept(lines), "so good,");
        // People repeat themselves, too.
        for real in [
            "no no no",
            "go go go let's go",
            "يلا يلا يلا نربح",
            "I know I know",
        ] {
            assert_eq!(kept(vec![line(real, 0.9)]), real);
        }
        assert_eq!(
            kept(vec![line("ha ha ha ha ha stop", 0.9)]),
            "ha ha ha stop"
        );
    }

    #[test]
    fn spellings_compare_equal() {
        assert_eq!(plain("  القَنـــاةُ! "), "القناه");
        assert_eq!(plain("أهلاً، Yo-YO 5"), "اهلا yo yo 5");
    }
}
