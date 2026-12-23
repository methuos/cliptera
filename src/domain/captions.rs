//! Burned-in captions (ASS) and the output layouts of Cuts & Subtitles. Pure text
//! and arithmetic.

use serde::{Deserialize, Serialize};

use super::auto_edit::Word;
use super::fonts::Fonts;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptionStyle {
    #[default]
    Clean,
    Bold,
    /// The word being spoken is coloured.
    Karaoke,
    /// Short, loud lines: the word being spoken is coloured and pops out
    /// larger.
    Pop,
    /// One large word at a time, each popping in as it is said.
    Word,
    /// Glowing letters; each word lights up as it is said.
    Neon,
}

impl CaptionStyle {
    pub const ALL: [Self; 6] = [
        Self::Clean,
        Self::Bold,
        Self::Karaoke,
        Self::Pop,
        Self::Word,
        Self::Neon,
    ];

    /// Each word has a moment of its own as it is said.
    fn word_by_word(self) -> bool {
        matches!(self, Self::Karaoke | Self::Pop | Self::Neon)
    }
}

/// Neon's glow when no colour is chosen for the letters: pink.
const NEON: u32 = 0xFF2BD6;

/// How see-through Neon's haze is, as ASS writes it (0 solid, 255 clear).
const GLOW: u8 = 0x20;

/// What is behind the subtitles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptionBackground {
    /// White letters with a black outline.
    #[default]
    None,
    /// Light letters on a dark box.
    Dark,
    /// Dark letters on a light box.
    Light,
}

impl CaptionBackground {
    pub const ALL: [Self; 3] = [Self::None, Self::Dark, Self::Light];

    /// The letters', the word being said's, the outline's or box's and the
    /// shadow's colours, as ASS writes them (alpha, blue, green, red). The
    /// letters are in `text` if one was chosen, `0xRRGGBB`.
    fn colours(self, text: Option<u32>) -> Colours {
        let mut colours = self.own_colours();
        if let Some(rgb) = text.map(|c| c & 0xFF_FFFF) {
            let (r, g, b) = (rgb >> 16 & 0xFF, rgb >> 8 & 0xFF, rgb & 0xFF);
            colours.text = format!("&H00{b:02X}{g:02X}{r:02X}");
            // The word being said stands apart from letters of its colour.
            let (said, other) = match self {
                Self::Light => (0x6D28D9, "&H141414&"),
                _ => (0xFFE52C, "&HFFFFFF&"),
            };
            let near = |shift: u32| (rgb >> shift & 0xFF).abs_diff(said >> shift & 0xFF);
            if near(16) + near(8) + near(0) < 200 {
                colours.said = other.into();
            }
        }
        colours
    }

    fn own_colours(self) -> Colours {
        match self {
            Self::None => Colours {
                text: "&H00FFFFFF".into(),
                said: "&H2CE5FF&".into(),
                back: "&H00000000",
                shadow: "&H96000000",
                glow: None,
            },
            // A little of the video shows through the dark box.
            Self::Dark => Colours {
                text: "&H00FFFFFF".into(),
                said: "&H2CE5FF&".into(),
                back: "&H26000000",
                shadow: "&H00000000",
                glow: None,
            },
            Self::Light => Colours {
                text: "&H00141414".into(),
                said: "&HD9286D&".into(),
                back: "&H00FFFFFF",
                shadow: "&H00000000",
                glow: None,
            },
        }
    }
}

struct Colours {
    text: String,
    /// Karaoke's colour for the word being said.
    said: String,
    back: &'static str,
    shadow: &'static str,
    /// Neon's glow, in place of the outline or box.
    glow: Option<String>,
}

/// How subtitles look: Settings → Cuts & Subtitles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaptionLook {
    pub background: CaptionBackground,
    pub fonts: Fonts,
    /// The letters' colour, `0xRRGGBB`; the background's own if `None`.
    pub color: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipLayout {
    /// The source's own shape.
    #[default]
    Original,
    /// 9:16, the whole frame over a blurred copy of itself.
    Blur,
    /// 9:16, centre crop.
    Fill,
}

impl ClipLayout {
    pub const ALL: [Self; 3] = [Self::Original, Self::Blur, Self::Fill];

    pub fn size(self, source: Option<(u32, u32)>) -> (u32, u32) {
        match self {
            Self::Blur | Self::Fill => (1080, 1920),
            Self::Original => {
                let (w, h) = source.unwrap_or((1920, 1080));
                ((w & !1).max(2), (h & !1).max(2))
            }
        }
    }

    /// Filter graph turning `[input]` into `[output]`.
    pub fn filter(self, input: &str, output: &str) -> String {
        match self {
            // boxblur blurs each plane by itself: a video whose two colour
            // planes are one (NV12) would come out half grey, half green.
            Self::Blur => format!(
                "[{input}]split=2[bg-src][fg-src];\
                 [bg-src]scale=270:480:force_original_aspect_ratio=increase,crop=270:480,\
                 format=yuv420p,boxblur=12:2,scale=1080:1920,setsar=1[bg];\
                 [fg-src]scale=1080:1920:force_original_aspect_ratio=decrease,setsar=1[fg];\
                 [bg][fg]overlay=(W-w)/2:(H-h)/2[{output}]"
            ),
            Self::Fill => format!(
                "[{input}]scale=1080:1920:force_original_aspect_ratio=increase,\
                 crop=1080:1920,setsar=1[{output}]"
            ),
            Self::Original => {
                format!("[{input}]scale=trunc(iw/2)*2:trunc(ih/2)*2,setsar=1[{output}]")
            }
        }
    }
}

/// Begins a text that is read from the right, whatever its first word is.
const RIGHT_TO_LEFT: &str = "\u{200f}";

fn is_arabic(text: &str) -> bool {
    text.chars().any(|c| matches!(c, '\u{0620}'..='\u{064a}'))
}

fn is_mostly_arabic(words: &[Word]) -> bool {
    let arabic = words.iter().filter(|w| is_arabic(&w.text)).count();
    let latin = |w: &&Word| w.text.contains(|c: char| c.is_ascii_alphabetic());
    arabic > words.iter().filter(latin).count()
}

/// The ASS document, or `None` when there is nothing to draw. Its fonts are
/// the two of `look`, which FFmpeg must be given.
pub fn ass(
    words: &[Word],
    style: CaptionStyle,
    look: CaptionLook,
    (width, height): (u32, u32),
) -> Option<String> {
    let mut events = String::new();
    let portrait = height > width;
    // Plain subtitles on a wide frame read better as longer lines.
    let limits = match (style, portrait) {
        (CaptionStyle::Clean, false) => WIDE,
        (CaptionStyle::Clean, true) => Limits {
            words: 5,
            chars: 24,
        },
        (CaptionStyle::Pop, _) => Limits {
            words: 3,
            chars: 16,
        },
        (CaptionStyle::Word, _) => Limits { words: 1, chars: 1 },
        _ => Limits {
            words: 4,
            chars: 20,
        },
    };
    let lines = group(words, limits);
    let mostly_arabic = is_mostly_arabic(words);
    // Type is sized from the narrow edge so it fits every layout.
    let unit = f64::from(width.min(height)) / 1080.0;
    let px = |v: f64| (v * unit).round().max(1.0) as u32;
    let (size, outline) = match style {
        CaptionStyle::Clean => (70.0, 5.0),
        CaptionStyle::Neon => (84.0, 4.0),
        CaptionStyle::Word => (124.0, 10.0),
        _ => (98.0, 8.0),
    };
    let mut colours = look.background.colours(look.color);
    // Neon glows on its own, in the colour chosen for the letters, around
    // white ones; it has no box.
    let neon = style == CaptionStyle::Neon;
    if neon {
        let rgb = look.color.unwrap_or(NEON) & 0xFF_FFFF;
        let (r, g, b) = (rgb >> 16 & 0xFF, rgb >> 8 & 0xFF, rgb & 0xFF);
        colours.text = "&H00FFFFFF".into();
        colours.glow = Some(format!("&H00{b:02X}{g:02X}{r:02X}"));
    }
    let mut free = 0.0;
    for (i, line) in lines.iter().enumerate() {
        let next = lines.get(i + 1).and_then(|l| l.first()).map(|w| w.start);
        // An Arabic sentence may begin with an English word.
        let right_to_left =
            line.iter().any(|w| is_arabic(&w.text)) && (mostly_arabic || is_mostly_arabic(line));
        // One font a line: the Arabic one where it has Arabic, its English
        // words included.
        let said: String = line.iter().map(|w| w.text.as_str()).collect();
        let face = look.fonts.face_for(&said);
        let mark = format!(
            "{{\\fn{}\\fs{:.0}{}}}{}",
            face.family,
            face.ass_size(size * unit),
            if neon {
                format!("\\blur{}", px(2.0))
            } else {
                String::new()
            },
            if right_to_left { RIGHT_TO_LEFT } else { "" }
        );
        let paint = Paint {
            style,
            text: &colours.text,
            said: &colours.said,
        };
        free = caption_events(&mut events, line, (free, next), paint, &mark);
    }
    if events.is_empty() {
        return None;
    }
    if neon {
        // A haze of the colour behind each caption, its letters and their
        // thin coloured edge sharp over it. The haze has no letters. Its tags
        // end the caption's first block: after the letters' own blur, which
        // would otherwise be the one used.
        let glow = format!(
            "\\1a&HFF&\\3a&H{GLOW:02X}&\\bord{}\\blur{}",
            px(outline * 3.5),
            px(14.0)
        );
        events = events
            .lines()
            .map(|line| {
                let (head, text) = line.split_once(",,0,0,0,,").unwrap_or((line, ""));
                let over = head.replacen("Dialogue: 0,", "Dialogue: 1,", 1);
                let haze = match text.find('}') {
                    Some(end) if text.starts_with('{') => {
                        format!("{}{glow}{}", &text[..end], &text[end..])
                    }
                    _ => format!("{{{glow}}}{text}"),
                };
                let haze = haze
                    .replace("\\alpha&H80&", "\\3a&HC0&")
                    .replace("\\alpha&H00&", &format!("\\3a&H{GLOW:02X}&"));
                format!("{head},,0,0,0,,{haze}\n{over},,0,0,0,,{text}\n")
            })
            .collect();
    }
    // A box is drawn around each row, padded; it casts no shadow.
    let (border_style, border, shadow) = match (&colours.glow, look.background) {
        (Some(_), _) => (1, px(outline), 0),
        (None, CaptionBackground::None) => (1, px(outline), 2),
        _ => (3, px(size * 0.2), 0),
    };
    let back = colours.glow.as_deref().unwrap_or(colours.back);
    let font = look.fonts.latin.face().family;
    // Portrait players cover the bottom with their own controls.
    let bottom = if portrait {
        f64::from(height) * 0.22
    } else {
        f64::from(height) * 0.07
    } as u32;
    // Encoding -1 takes the direction from the text, so Arabic and Hebrew
    // keep their word order even where a colour change splits the line.
    Some(format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {width}\nPlayResY: {height}\n\
         WrapStyle: 0\nScaledBorderAndShadow: yes\n\n[V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, \
         BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, \
         BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Caption,{font},{},{},&H000000FF,{},{},0,0,0,0,100,100,0,0,{border_style},{border},{shadow},2,{m},{m},{bottom},-1\n\
         \n\
         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n{events}",
        px(size),
        colours.text,
        back,
        colours.shadow,
        m = px(80.0),
    ))
}

/// The most one caption holds.
#[derive(Clone, Copy)]
struct Limits {
    words: usize,
    chars: usize,
}

/// Plain subtitles on a wide frame: the longest lines.
const WIDE: Limits = Limits {
    words: 9,
    chars: 40,
};

/// The words in the lines that plain subtitles on a wide video show.
pub fn lines(words: &[Word]) -> Vec<&[Word]> {
    group(words, WIDE)
}

/// A pause this long ends a caption.
pub const PAUSE: f64 = 0.7;

/// In the real words pasted for a video, a singer may hold a breath inside a
/// line: only a pause this long ends its caption there.
const PAUSE_IN_LINE: f64 = 2.0;

/// Words that belong to the next one; a line doesn't end with them.
const LEANS_ON_NEXT: &[&str] = &[
    "و", "في", "من", "على", "الى", "عن", "مع", "هذا", "هذه", "هاي", "هذي", "هاد", "هيدا", "يا",
    "ما", "مو", "لا", "ان", "انه", "اللي", "الي", "يلي", "الذي", "التي", "كل", "بس", "او", "ثم",
    "ال", "لما", "حتى", "لازم", "راح", "رح", "عم", "شو", "شنو", "كان", "اذا", "لو", "a", "an",
    "the", "of", "to", "in", "on", "at", "and", "or", "but", "for", "with", "my", "your", "his",
    "her", "our", "their", "this", "that", "these", "those", "i", "im", "ive", "we", "you", "they",
    "he", "she", "it", "is", "are", "was", "be", "so", "if", "not", "as", "by", "from", "than",
    "gonna", "can", "will", "would", "do", "dont", "just", "very",
];

/// Words that begin a new thought: a good place to break before.
const BEGINS: &[&str] = &[
    "and",
    "but",
    "or",
    "so",
    "because",
    "cause",
    "when",
    "while",
    "if",
    "then",
    "until",
    "before",
    "after",
    "لان",
    "لانه",
    "لكن",
    "بس",
    "بعدين",
    "عشان",
    "علشان",
    "مشان",
    "لما",
    "اذا",
    "لو",
    "يعني",
    "وبعدين",
    "ولكن",
    "ولما",
    "حتى",
    "قبل",
    "بعد",
];

fn ends_sentence(text: &str) -> bool {
    text.trim_end().ends_with(['.', '!', '?', '؟', '…', '。'])
}

/// Ends a word that ends a line of the real words pasted for a video: a
/// caption ends there too. Never shown.
pub const LINE_END: char = '\n';

pub fn ends_line(text: &str) -> bool {
    text.ends_with(LINE_END)
}

fn ends_clause(text: &str) -> bool {
    text.trim_end().ends_with([',', '،', ';', '؛', ':'])
}

/// Captions that end where the speaker pauses or a sentence or clause ends,
/// and otherwise are about equally long. A line of the real words pasted for
/// the video is shown whole when it fits half as much room again: it may take
/// two rows.
fn group(words: &[Word], limits: Limits) -> Vec<&[Word]> {
    let roomy = Limits {
        words: limits.words * 3 / 2,
        chars: limits.chars * 3 / 2,
    };
    let pause = match words.iter().any(|w| ends_line(&w.text)) {
        true => PAUSE_IN_LINE,
        false => PAUSE,
    };
    let mut lines = Vec::new();
    let mut from = 0;
    for i in 0..words.len() {
        let last = i + 1 == words.len();
        if last
            || words[i + 1].start - words[i].end > pause
            || ends_sentence(&words[i].text)
            || ends_line(&words[i].text)
        {
            let phrase = &words[from..=i];
            let whole_line =
                ends_line(&words[i].text) && (from == 0 || ends_line(&words[from - 1].text));
            if whole_line && phrase.len() <= roomy.words && chars(phrase) <= roomy.chars {
                lines.push(phrase);
            } else {
                lines.extend(break_phrase(phrase, limits));
            }
            from = i + 1;
        }
    }
    lines
}

fn chars(words: &[Word]) -> usize {
    let text: usize = words.iter().map(|w| w.text.trim().chars().count()).sum();
    text + words.len().saturating_sub(1)
}

/// Breaks one phrase where it costs least.
fn break_phrase(phrase: &[Word], limits: Limits) -> Vec<&[Word]> {
    let count = phrase.len();
    // best[i]: what the first i words cost at least, and where the last of
    // their captions begins.
    let mut best = vec![(f64::INFINITY, 0); count + 1];
    best[0].0 = 0.0;
    for to in 1..=count {
        for from in (0..to).rev() {
            let line = &phrase[from..to];
            // One word always fits, however long it is.
            if line.len() > 1 && (line.len() > limits.words || chars(line) > limits.chars) {
                break;
            }
            let cost = best[from].0 + line_cost(line, phrase.get(to), limits);
            if cost < best[to].0 {
                best[to] = (cost, from);
            }
        }
    }
    let mut lines = Vec::new();
    let mut to = count;
    while to > 0 {
        let from = best[to].1;
        lines.push(&phrase[from..to]);
        to = from;
    }
    lines.reverse();
    lines
}

fn line_cost(line: &[Word], next: Option<&Word>, limits: Limits) -> f64 {
    let Some(last) = line.last() else {
        return 0.0;
    };
    // Every caption costs something, and more so the emptier it is.
    let empty = 1.0 - chars(line).min(limits.chars) as f64 / limits.chars as f64;
    let mut cost = 0.3 + empty * empty;
    let clauses = line[..line.len() - 1]
        .iter()
        .filter(|w| ends_clause(&w.text));
    cost += 0.25 * clauses.count() as f64;
    if let Some(next) = next {
        if line.len() == 1 && chars(line) < 8 {
            cost += 0.5;
        }
        if ends_clause(&last.text) {
            cost -= 0.5;
        } else if LEANS_ON_NEXT.contains(&super::transcript::plain(&last.text).as_str()) {
            cost += 0.5;
        } else if BEGINS.contains(&super::transcript::plain(&next.text).as_str()) {
            cost -= 0.25;
        }
        cost -= (next.start - last.end).clamp(0.0, 0.5) * 0.6;
    }
    cost
}

/// Quick reading, in characters a second.
const READING: f64 = 17.0;

/// How a caption's words are coloured.
#[derive(Clone, Copy)]
struct Paint<'a> {
    style: CaptionStyle,
    text: &'a str,
    said: &'a str,
}

/// Writes one caption between the one before, which is gone at `free`, and the
/// next one; `mark` begins its text. Returns when it is gone itself.
fn caption_events(
    out: &mut String,
    line: &[Word],
    (free, next): (f64, Option<f64>),
    paint: Paint<'_>,
    mark: &str,
) -> f64 {
    let style = paint.style;
    let text: Vec<String> = line
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let text = clean(&w.text);
            // A caption's end is its comma.
            let text = match i + 1 == line.len() {
                true => text.trim_end_matches([',', '،', ';', '؛', ':']).to_owned(),
                false => text,
            };
            match style {
                CaptionStyle::Clean => text,
                _ => text.to_uppercase(),
            }
        })
        .collect();
    let (Some(first), Some(last)) = (line.first(), line.last()) else {
        return free;
    };
    let start = (first.start - 0.05)
        .max(free)
        .max(0.0)
        .min(first.start.max(free));
    // Long enough to read, without flicker before a line that follows closely
    // and never over it.
    let reading = chars(line) as f64 / READING;
    let mut finish = (last.end + 0.25).max(start + reading.clamp(0.9, 4.0));
    finish = finish.min((last.end + 1.5).max(start + 0.9));
    if let Some(next) = next {
        if next - finish < 0.4 {
            finish = next - 0.05;
        }
    }
    let finish = finish.max(start);
    if !style.word_by_word() {
        let text = text.join(" ");
        if !text.trim().is_empty() {
            // One word at a time pops in, from smaller to a little larger
            // and back.
            let entrance = match style {
                CaptionStyle::Word => {
                    "\\fad(40,0)\\fscx70\\fscy70\\t(0,110,\\fscx108\\fscy108)\\t(110,190,\\fscx100\\fscy100)"
                }
                _ => "\\fad(60,60)",
            };
            let text = format!("{{{entrance}}}{mark}{text}");
            event(out, "Caption", start, finish, &text);
        }
        return finish;
    }
    // The letters' colour, as \\c writes it: no alpha.
    let back = format!("&H{}&", &paint.text[4..]);
    for (i, word) in line.iter().enumerate() {
        // Each state lasts until the next word so the line never blinks.
        let from = if i == 0 { start } else { word.start.max(start) };
        let until = line.get(i + 1).map_or(finish, |next| next.start.max(from));
        let coloured: Vec<String> = text
            .iter()
            .enumerate()
            .map(|(j, t)| match style {
                // Lit once said; dim until then.
                CaptionStyle::Neon if j > i => format!("{{\\alpha&H80&}}{t}{{\\alpha&H00&}}"),
                CaptionStyle::Neon => t.clone(),
                // Grows as it is said, then stays a little larger.
                CaptionStyle::Pop if i == j => format!(
                    "{{\\c{}\\t(0,90,\\fscx120\\fscy120)\\t(90,180,\\fscx112\\fscy112)}}{t}\
                     {{\\c{back}\\fscx100\\fscy100}}",
                    paint.said
                ),
                _ if i == j => format!("{{\\c{}}}{t}{{\\c{back}}}", paint.said),
                _ => t.clone(),
            })
            .collect();
        let text = format!("{mark}{}", coloured.join(" "));
        event(out, "Caption", from, until.min(finish), &text);
    }
    finish
}

fn event(out: &mut String, style: &str, start: f64, end: f64, text: &str) {
    if end - start < 0.01 || text.trim().is_empty() {
        return;
    }
    out.push_str(&format!(
        "Dialogue: 0,{},{},{style},,0,0,0,,{text}\n",
        stamp(start),
        stamp(end)
    ));
}

pub(super) fn stamp(t: f64) -> String {
    let cs = (t.max(0.0) * 100.0).round() as u64;
    format!(
        "{}:{:02}:{:02}.{:02}",
        cs / 360_000,
        cs / 6_000 % 60,
        cs / 100 % 60,
        cs % 100
    )
}

/// Speech must never become ASS override tags or new events.
pub(super) fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '{' | '}' | '\\') && !c.is_control())
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOK: CaptionLook = CaptionLook {
        background: CaptionBackground::None,
        fonts: Fonts {
            latin: crate::domain::fonts::LatinFont::Montserrat,
            arabic: crate::domain::fonts::ArabicFont::Almarai,
        },
        color: None,
    };

    /// `line` without the font each caption begins with.
    fn unfonted(line: &str) -> String {
        let mut out = line.to_owned();
        while let Some(at) = out.find("{\\fn") {
            let end = out[at..].find('}').map_or(out.len(), |end| at + end + 1);
            out.replace_range(at..end, "");
        }
        out
    }

    fn word(text: &str, start: f64, end: f64) -> Word {
        Word {
            text: text.into(),
            start,
            end,
        }
    }

    #[test]
    fn caption_text_cannot_inject_ass_markup() {
        let doc = ass(
            &[word("{\\an8}hi\nDialogue:", 0.0, 1.0)],
            CaptionStyle::Clean,
            LOOK,
            (1080, 1920),
        )
        .unwrap();
        let events = doc.split("[Events]").nth(1).unwrap();
        let events = unfonted(&events.replace("{\\fad(60,60)}", ""));
        assert!(!events.contains('{') && !events.contains('\\'));
        assert_eq!(events.matches("\nDialogue: ").count(), 1);
    }

    #[test]
    fn lines_stay_readable_and_never_overlap() {
        // A quick word, a close follower, then one far away.
        let words = [
            word("Go!", 0.0, 0.1),
            word("Now.", 0.5, 0.7),
            word("Later.", 5.0, 5.1),
        ];
        let doc = ass(&words, CaptionStyle::Clean, LOOK, (1080, 1920)).unwrap();
        assert!(doc.contains("0:00:00.00,0:00:00.45"), "{doc}");
        assert!(doc.contains("0:00:00.45,0:00:01.35"), "{doc}");
        assert!(doc.contains("0:00:04.95,0:00:05.85"), "{doc}");
    }

    /// Words of 0.3 s each, one after the other.
    fn spoken(text: &str) -> Vec<Word> {
        text.split(' ')
            .enumerate()
            .map(|(i, text)| word(text, i as f64 * 0.3, i as f64 * 0.3 + 0.3))
            .collect()
    }

    fn lines(text: &str, style: CaptionStyle, size: (u32, u32)) -> Vec<String> {
        let doc = ass(&spoken(text), style, LOOK, size).unwrap();
        doc.lines()
            .filter(|line| line.starts_with("Dialogue: "))
            .map(|line| line.rsplit(",,0,0,0,,").next().unwrap().to_owned())
            .map(|line| unfonted(&line.replace("{\\fad(60,60)}", "")).replace(RIGHT_TO_LEFT, ""))
            .collect()
    }

    const WIDE: (u32, u32) = (1920, 1080);
    const TALL: (u32, u32) = (1080, 1920);

    #[test]
    fn one_word_shows_each_word_by_itself_popping_in() {
        let doc = ass(&spoken("so wait for it"), CaptionStyle::Word, LOOK, TALL).unwrap();
        let events: Vec<&str> = doc
            .lines()
            .filter(|l| l.starts_with("Dialogue: "))
            .collect();
        assert_eq!(events.len(), 4);
        for (event, said) in events.iter().zip(["SO", "WAIT", "FOR", "IT"]) {
            assert!(event.contains("\\fscx70\\fscy70\\t(0,110,"), "{event}");
            assert!(event.ends_with(said), "{event}");
        }
        // Larger than Bold.
        assert!(
            doc.contains("Style: Caption,Montserrat ExtraBold,124,"),
            "{doc}"
        );
    }

    #[test]
    fn pop_colours_and_grows_the_word_being_said_on_short_lines() {
        let doc = ass(
            &spoken("this is the best moment ever"),
            CaptionStyle::Pop,
            LOOK,
            TALL,
        );
        let doc = doc.unwrap();
        let events: Vec<&str> = doc
            .lines()
            .filter(|l| l.starts_with("Dialogue: "))
            .collect();
        // Six words, three a line at most, one event a word.
        assert_eq!(events.len(), 6);
        assert!(events[0].contains("{\\c&H2CE5FF&\\t(0,90,\\fscx120\\fscy120)"));
        assert!(events[0].contains("THIS{\\c&HFFFFFF&\\fscx100\\fscy100} IS"));
        let said = lines("this is the best moment ever", CaptionStyle::Pop, TALL);
        assert!(said.iter().all(|l| !l.contains("BEST MOMENT EVER THIS")));
    }

    #[test]
    fn neon_glows_in_the_chosen_colour_and_lights_words_as_they_are_said() {
        let doc = ass(&spoken("light it up"), CaptionStyle::Neon, LOOK, TALL).unwrap();
        // White letters, a pink outline blurred into a glow, no shadow.
        assert!(
            doc.contains("Caption,Montserrat ExtraBold,84,&H00FFFFFF,&H000000FF,&H00D62BFF,"),
            "{doc}"
        );
        assert!(doc.contains(",1,4,0,2,"), "{doc}");
        // Each caption twice: its glow below, its letters above.
        let glows: Vec<&str> = doc
            .lines()
            .filter(|l| l.starts_with("Dialogue: 0,"))
            .collect();
        let events: Vec<&str> = doc
            .lines()
            .filter(|l| l.starts_with("Dialogue: 1,"))
            .collect();
        assert_eq!((glows.len(), events.len()), (3, 3));
        // The haze's tags come after the letters' blur: its own is the one
        // used.
        let haze = "\\blur2\\1a&HFF&\\3a&H20&\\bord14\\blur14}";
        assert!(
            glows
                .iter()
                .all(|l| l.contains(haze) && !l.contains("\\alpha")),
            "{doc}"
        );
        assert!(events
            .iter()
            .all(|l| !l.contains("\\bord") && l.contains("\\blur2")));
        // Words not yet said are dim; said ones lit.
        let dim = |word: &str| format!("{{\\alpha&H80&}}{word}{{\\alpha&H00&}}");
        assert!(events[0].ends_with(&format!("LIGHT {} {}", dim("IT"), dim("UP"))));
        assert!(events[2].ends_with("LIGHT IT UP"));
        // A box chosen in Settings gives way to the glow; a colour chosen
        // there is the glow's.
        let look = CaptionLook {
            background: CaptionBackground::Light,
            color: Some(0x22D3EE),
            ..LOOK
        };
        let doc = ass(&spoken("light it up"), CaptionStyle::Neon, look, TALL).unwrap();
        assert!(
            doc.contains("&H00FFFFFF,&H000000FF,&H00EED322,&H00000000,0,0,0,0,100,100,0,0,1,4,0,")
        );
    }

    #[test]
    fn a_line_of_the_real_words_is_shown_whole() {
        let said = |text: &str, from: f64| -> Vec<Word> {
            let mut words: Vec<Word> = text
                .split(' ')
                .enumerate()
                .map(|(i, w)| word(w, from + i as f64 * 0.3, from + i as f64 * 0.3 + 0.3))
                .collect();
            words.last_mut().unwrap().text.push(LINE_END);
            words
        };
        let mut words = said("Gather at the altering", 0.0);
        words.extend(said(
            "Blessed are the rich may we labor and deliver them more",
            1.2,
        ));
        let limits = Limits {
            words: 4,
            chars: 20,
        };
        let shown: Vec<String> = group(&words, limits)
            .iter()
            .map(|line| {
                line.iter()
                    .map(|w| w.text.trim())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        // The first fits half as much room again and stays whole; the long
        // one is broken as any other.
        assert_eq!(shown[0], "Gather at the altering");
        assert!(shown.len() > 2, "{shown:?}");
        assert!(shown[1..].iter().all(|line| line.split(' ').count() <= 4));
        // A breath inside a line doesn't break it; a long pause does.
        let mut held = said("All doomed", 0.0);
        held[1].start += 1.2;
        held[1].end += 1.2;
        assert_eq!(group(&held, limits).len(), 1);
        held[1].start += 1.0;
        held[1].end += 1.0;
        assert_eq!(group(&held, limits).len(), 2);
        // Heard words, not pasted, are broken as ever.
        let heard: Vec<Word> = ["gather", "at", "the", "altering", "now"]
            .iter()
            .enumerate()
            .map(|(i, w)| word(w, i as f64 * 0.3, i as f64 * 0.3 + 0.3))
            .collect();
        assert!(group(&heard, limits)[0].len() < 5);
    }

    #[test]
    fn captions_end_where_a_clause_or_sentence_ends() {
        assert_eq!(
            lines(
                "يا شباب والله شوفوا هذا الـ gameplay، لازم نربح هالمرة! بعدين نرجع نلعب",
                CaptionStyle::Clean,
                WIDE
            ),
            [
                "يا شباب والله شوفوا هذا الـ gameplay",
                "لازم نربح هالمرة!",
                "بعدين نرجع نلعب"
            ]
        );
        assert_eq!(
            lines(
                "Okay guys, watch this, I'm going to push mid right now and nobody is stopping me.",
                CaptionStyle::Clean,
                WIDE
            ),
            [
                "Okay guys, watch this",
                "I'm going to push mid right now",
                "and nobody is stopping me."
            ]
        );
    }

    #[test]
    fn no_word_is_left_alone_and_no_line_ends_in_the_middle_of_a_thought() {
        for (text, size) in [
            (
                "we have to get out of the building before it goes down",
                TALL,
            ),
            ("لازم نطلع من البيت قبل ما يجي العدو علينا", TALL),
            (
                "this is the best game I have played in a very long time",
                TALL,
            ),
        ] {
            let lines = lines(text, CaptionStyle::Clean, size);
            assert_eq!(lines.join(" "), text);
            for line in &lines {
                assert!(line.split(' ').count() > 1, "{lines:?}");
                assert!(line.chars().count() <= 24, "{lines:?}");
            }
            let weak = lines[..lines.len() - 1].iter().filter(|line| {
                let last = line.rsplit(' ').next().unwrap();
                LEANS_ON_NEXT.contains(&super::super::transcript::plain(last).as_str())
            });
            assert_eq!(weak.count(), 0, "{lines:?}");
        }
        // A word that is too long still appears.
        let long = "a".repeat(60);
        assert_eq!(lines(&long, CaptionStyle::Clean, TALL), [long.as_str()]);
    }

    #[test]
    fn arabic_sentences_are_read_from_the_right_whatever_they_begin_with() {
        let marked = |text: &str, style| -> Vec<bool> {
            let doc = ass(&spoken(text), style, LOOK, WIDE).unwrap();
            doc.lines()
                .filter(|line| line.starts_with("Dialogue: "))
                .map(|line| line.contains(RIGHT_TO_LEFT))
                .collect()
        };
        // One word at a time has no sentence to read in either direction.
        for style in CaptionStyle::ALL
            .into_iter()
            .filter(|s| *s != CaptionStyle::Word)
        {
            let arabic = marked("okay يا شباب شوفوا هذا. Let's go!", style);
            assert!(arabic[0], "{style:?}");
            assert!(!arabic[arabic.len() - 1], "{style:?}: an English line");
            let english = marked("okay guys يلا let's push mid right now", style);
            assert!(english.iter().all(|marked| !marked), "{style:?}");
        }
        let doc = ass(&spoken("okay يا شباب"), CaptionStyle::Karaoke, LOOK, WIDE).unwrap();
        assert!(
            doc.contains(",,0,0,0,,{\\fnAlmarai ExtraBold\\fs98}\u{200f}{\\c&H2CE5FF&}OKAY"),
            "{doc}"
        );
    }

    #[test]
    fn captions_stay_long_enough_to_read() {
        // Thirty characters in half a second, then silence.
        let words: Vec<Word> = (0..6)
            .map(|i| word("words", f64::from(i) * 0.08, f64::from(i) * 0.08 + 0.08))
            .collect();
        let doc = ass(&words, CaptionStyle::Clean, LOOK, WIDE).unwrap();
        assert!(doc.contains("0:00:00.00,0:00:01.98"), "{doc}");
    }

    #[test]
    fn karaoke_states_are_contiguous_and_no_words_draw_nothing() {
        let words = [word("hello", 0.0, 0.4), word("there", 0.6, 1.0)];
        let doc = ass(&words, CaptionStyle::Karaoke, LOOK, (1080, 1920)).unwrap();
        assert!(doc.contains("0:00:00.00,0:00:00.60"), "{doc}");
        assert!(doc.contains("0:00:00.60,0:00:01.25"), "{doc}");
        assert!(doc.lines().any(|l| l.starts_with("Style: Caption")));
        for style in doc.lines().filter(|l| l.starts_with("Style: ")) {
            assert!(style.ends_with(",-1"), "direction must follow the text");
        }
        assert_eq!(ass(&[], CaptionStyle::Bold, LOOK, (1080, 1920)), None);
    }

    #[test]
    fn plain_subtitles_use_longer_lines_on_wide_video() {
        let words: Vec<_> = (0..8)
            .map(|i| word("abc", f64::from(i) * 0.3, f64::from(i) * 0.3 + 0.3))
            .collect();
        let lines = |style, size| {
            ass(&words, style, LOOK, size)
                .unwrap()
                .matches("Dialogue")
                .count()
        };
        assert_eq!(lines(CaptionStyle::Clean, (1920, 1080)), 1);
        assert_eq!(lines(CaptionStyle::Clean, (1080, 1920)), 2);
        assert_eq!(lines(CaptionStyle::Bold, (1920, 1080)), 2);
    }

    #[test]
    fn every_layout_has_even_dimensions() {
        for layout in ClipLayout::ALL {
            let (w, h) = layout.size(Some((1281, 721)));
            assert_eq!((w % 2, h % 2), (0, 0));
        }
    }

    #[test]
    fn a_chosen_colour_paints_the_letters_and_the_said_word_stays_apart() {
        let words = [word("hello", 0.0, 0.4), word("there", 0.6, 1.0)];
        let doc = |background, color| {
            let look = CaptionLook {
                background,
                color,
                ..LOOK
            };
            ass(&words, CaptionStyle::Karaoke, look, TALL).unwrap()
        };
        // Pink letters, the word said still yellow; back to pink after it.
        let pink = doc(CaptionBackground::Dark, Some(0xFF5FCB));
        let style = pink
            .lines()
            .find(|l| l.starts_with("Style: Caption"))
            .unwrap();
        assert!(
            style.contains(",&H00CB5FFF,&H000000FF,&H26000000,"),
            "{style}"
        );
        assert!(pink.contains("{\\c&H2CE5FF&}HELLO{\\c&HCB5FFF&}"), "{pink}");
        // Yellow letters: the word said is white, not lost among them.
        let yellow = doc(CaptionBackground::None, Some(0xFFE52C));
        assert!(
            yellow.contains("{\\c&HFFFFFF&}HELLO{\\c&H2CE5FF&}"),
            "{yellow}"
        );
        // On a light box, purple letters: the word said is dark.
        let purple = doc(CaptionBackground::Light, Some(0xA66CFF));
        assert!(purple.contains("{\\c&H141414&}HELLO"), "{purple}");
        // None chosen: the background's own.
        assert_eq!(
            doc(CaptionBackground::None, None),
            ass(&words, CaptionStyle::Karaoke, LOOK, TALL).unwrap()
        );
    }

    #[test]
    fn a_box_behind_the_words_takes_the_other_brightness() {
        let words = [word("hello", 0.0, 0.4), word("there", 0.6, 1.0)];
        let style = |background, caption| {
            let look = CaptionLook { background, ..LOOK };
            let doc = ass(&words, caption, look, TALL).unwrap();
            let style = doc
                .lines()
                .find(|l| l.starts_with("Style: Caption"))
                .unwrap();
            (style.to_owned(), doc)
        };
        // Outlined white letters, as before: no box.
        let (none, _) = style(CaptionBackground::None, CaptionStyle::Clean);
        assert!(
            none.contains(",&H00FFFFFF,&H000000FF,&H00000000,&H96000000,0,"),
            "{none}"
        );
        assert!(none.contains(",0,0,1,5,2,2,"), "{none}");
        // Light letters on a dark box, padded, with no shadow box.
        let (dark, _) = style(CaptionBackground::Dark, CaptionStyle::Clean);
        assert!(
            dark.contains(",&H00FFFFFF,&H000000FF,&H26000000,&H00000000,0,"),
            "{dark}"
        );
        assert!(dark.contains(",0,0,3,14,0,2,"), "{dark}");
        // Dark letters on a light box; the word being said in violet, then
        // dark again.
        let (light, doc) = style(CaptionBackground::Light, CaptionStyle::Karaoke);
        assert!(
            light.contains(",&H00141414,&H000000FF,&H00FFFFFF,&H00000000,0,"),
            "{light}"
        );
        assert!(
            doc.contains("{\\c&HD9286D&}HELLO{\\c&H141414&} THERE"),
            "{doc}"
        );
    }

    #[test]
    fn each_line_is_set_in_its_language_s_font_at_one_letter_height() {
        use crate::domain::fonts::{ArabicFont, LatinFont};
        let look = CaptionLook {
            background: CaptionBackground::None,
            fonts: Fonts {
                latin: LatinFont::BebasNeue,
                arabic: ArabicFont::Changa,
            },
            color: None,
        };
        let mut words = spoken("Let's go now.");
        words.extend(spoken("يلا يا شباب").into_iter().map(|mut w| {
            w.start += 5.0;
            w.end += 5.0;
            w
        }));
        let doc = ass(&words, CaptionStyle::Clean, look, TALL).unwrap();
        let events: Vec<&str> = doc.lines().filter(|l| l.starts_with("Dialogue")).collect();
        // Bebas Neue: a short line, so 70 × 0.4587 / 0.700 × 1.300.
        assert!(
            events[0].contains("{\\fnBebas Neue\\fs60}"),
            "{}",
            events[0]
        );
        // Changa: tall lines, so a larger size for the same letters.
        assert!(
            events[1].contains("{\\fnChanga ExtraBold\\fs104}"),
            "{}",
            events[1]
        );
        // The style names the English font; nothing asks libass for bold.
        assert!(doc.contains("Style: Caption,Bebas Neue,70,"), "{doc}");
    }
}
