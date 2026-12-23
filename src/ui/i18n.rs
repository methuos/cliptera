//! The window's language for what Rust writes into it: statuses, notes and
//! messages. The Slint files' own strings are translated by Slint, from the
//! same catalogue, `i18n/ar/LC_MESSAGES/cliptera.po`.
//!
//! A message made with `format!` is found by its template: `{}` in an
//! entry's English stands for any text, and `{0}`, `{1}`… in its Arabic for
//! the first, second… of them, themselves translated when the catalogue has
//! exactly them. `{0!}` is a message of its own, such as the reason in
//! "Not saved: {}", and may be one with a template too; without the mark a
//! name that reads like a message stays as it is. What the catalogue doesn't
//! have is shown as it is.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use slint::SharedString;

use crate::domain::Language;

const ARABIC: &str = include_str!("../../i18n/ar/LC_MESSAGES/cliptera.po");

thread_local! {
    static LANGUAGE: Cell<Language> = const { Cell::new(Language::English) };
    static CATALOGUE: Catalogue = Catalogue::parse(ARABIC);
    static SEEN: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// Shows what Rust writes in `language` from now on.
pub fn set(language: Language) {
    LANGUAGE.with(|current| current.set(language));
    SEEN.with(|seen| seen.borrow_mut().clear());
}

pub fn language() -> Language {
    LANGUAGE.with(Cell::get)
}

/// Shows the window in `language`: what Rust writes, and the Slint files'
/// own strings. Slint switches only once a window has been made.
pub fn choose(language: Language) {
    set(language);
    let code = match language {
        Language::English => "",
        Language::Arabic => "ar",
    };
    if let Err(error) = slint::select_bundled_translation(code) {
        tracing::warn!("No {code} translation: {error}");
    }
}

/// `text` in the window's language.
pub fn tr(text: impl AsRef<str>) -> SharedString {
    translate(text.as_ref()).into()
}

/// `.tr()` at the end of a text being made.
pub trait Translate {
    fn tr(&self) -> SharedString;
}

impl<T: AsRef<str>> Translate for T {
    fn tr(&self) -> SharedString {
        tr(self)
    }
}

pub fn translate(text: &str) -> String {
    if language() == Language::English || !text.bytes().any(|b| b.is_ascii_alphabetic()) {
        return text.to_owned();
    }
    if let Some(known) = SEEN.with(|seen| seen.borrow().get(text).cloned()) {
        return known;
    }
    let translated = CATALOGUE.with(|catalogue| catalogue.translate(text));
    SEEN.with(|seen| {
        let mut seen = seen.borrow_mut();
        if seen.len() > 4096 {
            seen.clear();
        }
        seen.insert(text.to_owned(), translated.clone());
    });
    translated
}

/// `items`, each already in the window's language, said as one list:
/// "a, b and c", or in Arabic "أ وب وج".
pub fn list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [first @ .., last] if language() == Language::English => {
            format!("{} and {last}", first.join(", "))
        }
        [first, rest @ ..] => rest
            .iter()
            .fold(first.clone(), |said, item| format!("{said} و{item}")),
    }
}

struct Template {
    /// The English around each `{}`.
    pieces: Vec<String>,
    arabic: String,
}

#[derive(Default)]
struct Catalogue {
    exact: HashMap<String, String>,
    /// Longest first: the most precise wins.
    templates: Vec<Template>,
}

impl Catalogue {
    fn parse(po: &str) -> Self {
        let mut catalogue = Self::default();
        for (english, arabic) in entries(po) {
            if english.is_empty() || arabic.is_empty() {
                continue;
            }
            if english.contains("{}") {
                let pieces = english.split("{}").map(str::to_owned).collect();
                catalogue.templates.push(Template { pieces, arabic });
            } else {
                catalogue.exact.insert(english, arabic);
            }
        }
        let fixed = |t: &Template| t.pieces.iter().map(String::len).sum::<usize>();
        catalogue
            .templates
            .sort_by_key(|t| std::cmp::Reverse(fixed(t)));
        catalogue
    }

    fn translate(&self, text: &str) -> String {
        if let Some(arabic) = self.exact.get(text) {
            return arabic.clone();
        }
        // How much of a step is done stands after it.
        if let Some((step, share)) = text.rsplit_once(" — ") {
            if share
                .strip_suffix('%')
                .is_some_and(|n| n.parse::<u32>().is_ok())
            {
                return format!("{} — {share}", self.translate(step));
            }
        }
        for template in &self.templates {
            if let Some(parts) = matches(&template.pieces, text) {
                return fill(&template.arabic, |index, message| {
                    let part = *parts.get(index)?;
                    // Always shorter than `text`, so this ends.
                    Some(match message {
                        true => self.translate(part),
                        false => self.exact.get(part).map_or(part, String::as_str).to_owned(),
                    })
                });
            }
        }
        text.to_owned()
    }
}

/// What `{}` stands for in each place, if `text` is the template's.
fn matches<'a>(pieces: &[String], text: &'a str) -> Option<Vec<&'a str>> {
    let (first, rest) = pieces.split_first()?;
    let (last, middle) = rest.split_last()?;
    let mut left = text.strip_prefix(first.as_str())?;
    left = left.strip_suffix(last.as_str())?;
    let mut parts = Vec::new();
    for piece in middle {
        // The shortest text before the next piece; never empty, and a whole
        // letter long at least: a name may begin with an Arabic one.
        let first = left.chars().next()?.len_utf8();
        let at = left[first..].find(piece.as_str())? + first;
        parts.push(&left[..at]);
        left = &left[at + piece.len()..];
    }
    if left.is_empty() {
        return None;
    }
    parts.push(left);
    Some(parts)
}

/// The Arabic with `{0}`, `{1!}`… or, in order, `{}` filled in by `part`,
/// which is told whether it is a message of its own.
fn fill(arabic: &str, part: impl Fn(usize, bool) -> Option<String>) -> String {
    let mut out = String::with_capacity(arabic.len() + 16);
    let mut next = 0;
    let mut rest = arabic;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let inside = &after[..close];
        let (index, message) = match inside.strip_suffix('!') {
            Some(index) => (index, true),
            None => (inside, false),
        };
        let index = if index.is_empty() {
            next += 1;
            Some(next - 1)
        } else {
            index.parse::<usize>().ok()
        };
        match index.and_then(|index| part(index, message)) {
            Some(part) => out.push_str(&part),
            None => out.push_str(&rest[open..open + close + 2]),
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// The `msgid`/`msgstr` pairs of a .po file, unescaped.
fn entries(po: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let (mut id, mut text) = (String::new(), String::new());
    let mut into_id = true;
    let mut flush = |id: &mut String, text: &mut String| {
        if !id.is_empty() {
            out.push((std::mem::take(id), std::mem::take(text)));
        }
        id.clear();
        text.clear();
    };
    for line in po.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("msgid ") {
            flush(&mut id, &mut text);
            into_id = true;
            id.push_str(&unquote(rest));
        } else if let Some(rest) = line.strip_prefix("msgstr ") {
            into_id = false;
            text.push_str(&unquote(rest));
        } else if line.starts_with('"') {
            if into_id {
                id.push_str(&unquote(line));
            } else {
                text.push_str(&unquote(line));
            }
        }
    }
    flush(&mut id, &mut text);
    out
}

fn unquote(quoted: &str) -> String {
    let inner = quoted.trim().trim_start_matches('"').trim_end_matches('"');
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PO: &str = r#"
msgid ""
msgstr "Language: ar\n"

msgid "Ready"
msgstr "جاهز"

msgid "moments"
msgstr "لحظات"

msgid "Hook: {} {}, {} s, played before the video"
msgstr "الخطاف: {0} {1}، {2} ث، يُعرض قبل الفيديو"

msgid "Saved {}"
msgstr "حُفظ {}"

msgid "Couldn't write to {}: {}"
msgstr "تعذّرت الكتابة في {}: {}"

msgid "Not saved: {}"
msgstr "لم يُحفظ: {!}"

msgid "Untranslated"
msgstr ""
"#;

    #[test]
    fn messages_and_their_templates_are_translated() {
        let catalogue = Catalogue::parse(PO);
        assert_eq!(catalogue.translate("Ready"), "جاهز");
        assert_eq!(
            catalogue.translate("Hook: 3 moments, 6.5 s, played before the video"),
            "الخطاف: 3 لحظات، 6.5 ث، يُعرض قبل الفيديو"
        );
        assert_eq!(catalogue.translate("Saved clip.mp4"), "حُفظ clip.mp4");
        // Names in Arabic, wherever they are in the message.
        assert_eq!(
            catalogue.translate("Couldn't write to مقاطعي: Permission denied"),
            "تعذّرت الكتابة في مقاطعي: Permission denied"
        );
        assert_eq!(catalogue.translate("Saved رحمة.mp4"), "حُفظ رحمة.mp4");
        // A reason is a message of its own; a name that reads like one isn't.
        assert_eq!(
            catalogue.translate("Not saved: Couldn't write to a: Ready"),
            "لم يُحفظ: تعذّرت الكتابة في a: جاهز"
        );
        assert_eq!(
            catalogue.translate("Saved Saved clip.mp4"),
            "حُفظ Saved clip.mp4"
        );
        // So is the step before its share.
        assert_eq!(catalogue.translate("Ready — 40%"), "جاهز — 40%");
        assert_eq!(catalogue.translate("Saved a — b"), "حُفظ a — b");
        // Shown as it is: what the catalogue lacks, or has without Arabic.
        assert_eq!(catalogue.translate("Untranslated"), "Untranslated");
        assert_eq!(catalogue.translate("Saved "), "Saved ");
        assert_eq!(catalogue.translate("something else"), "something else");
    }

    #[test]
    fn english_is_shown_as_written() {
        set(Language::English);
        assert_eq!(translate("Ready"), "Ready");
    }

    #[test]
    fn what_cliptera_writes_is_shown_in_arabic() {
        set(Language::Arabic);
        assert_eq!(
            translate("Hook: 2 moments, 4.5 s, played before the video"),
            "الهوك: 2 لحظات، 4.5 ث، يُعرض قبل الفيديو"
        );
        assert_eq!(translate("Subtitles are ready"), "الترجمة جاهزة");
        // How subtitles look: the fonts' names stay.
        assert_eq!(
            translate("Outlined · Montserrat, Almarai"),
            "محدَّد · Montserrat، Almarai"
        );
        assert_eq!(
            translate("Dark box · #FFE52C letters · Anton, Cairo"),
            "صندوق داكن · حروف #FFE52C · Anton، Cairo"
        );
        assert_eq!(translate("Saved clip.mp4"), "حُفظ clip.mp4");
        // Projects: the names in a message stay in their places.
        assert_eq!(
            translate("film.cliptera: the project is damaged"),
            "film.cliptera: المشروع تالف"
        );
        assert_eq!(
            translate("a.mp4 can't be used for b.mp4: it is too short"),
            "لا يمكن استخدام a.mp4 بدل b.mp4: إنه أقصر من اللازم"
        );
        assert_eq!(translate("12 minutes ago"), "قبل 12 دقيقة");
        // A download its site sent without sound.
        assert_eq!(
            translate("Saved, but Instagram sends this video without sound"),
            "حُفظ، لكن Instagram يرسل هذا الفيديو بلا صوت"
        );
        assert_eq!(
            translate("Saved, but the site sends this video without sound"),
            "حُفظ، لكن الموقع يرسل هذا الفيديو بلا صوت"
        );
        assert_eq!(
            translate("Instagram sends this video without sound, so there is none to save"),
            "يرسل Instagram هذا الفيديو بلا صوت، فلا صوت لحفظه"
        );
        assert_eq!(translate("No sound"), "بلا صوت");
        // Cliptera opened while its media tools are updated.
        assert_eq!(
            translate(crate::ui::waiting::UPDATING),
            "جارٍ تحديث أدوات الوسائط…"
        );
        assert_eq!(
            translate(crate::ui::waiting::STARTING),
            "جارٍ تشغيل Cliptera…"
        );
        // A name stays as it is.
        assert_eq!(translate("my stream.mp4"), "my stream.mp4");
        set(Language::English);
        assert_eq!(translate("Subtitles are ready"), "Subtitles are ready");
    }

    #[test]
    fn work_in_progress_is_told_in_arabic() {
        set(Language::Arabic);
        // As Edit's export and Cuts & Subtitles write them, percent and time left.
        for (english, arabic) in [
            ("Rendering 45%", "جارٍ الإخراج 45%"),
            ("Finishing", "جارٍ الإنهاء"),
            ("Detecting the language 30%", "جارٍ تحديد اللغة 30%"),
            (
                "Writing Arabic subtitles 30%",
                "جارٍ كتابة الترجمة (العربية) 30%",
            ),
            (
                "Writing English subtitles 3% · 2 min left",
                "جارٍ كتابة الترجمة (الإنجليزية) 3% · يتبقى 2 د",
            ),
            (
                "Writing Arabic subtitles 50% · 40 s left",
                "جارٍ كتابة الترجمة (العربية) 50% · يتبقى 40 ث",
            ),
        ] {
            assert_eq!(translate(english), arabic);
        }
        set(Language::English);
    }

    #[test]
    fn results_and_reasons_are_in_arabic() {
        // As they are written, what is inside another message included.
        let said = [
            "12 words written. Check them, then press Cut pauses.",
            "Saved a.mp4 · 3 pauses cut, 0:01:00 → 0:00:50",
            "Saved a.mp4 · 1 pause cut, 0:01:00 → 0:00:50, no words were heard",
            "Saved a.mp4 · nothing was quiet enough to cut, no words were heard",
            "Saved a.mp4 · subtitles added",
            "Saved a_parts · 12 parts",
            "The subtitles show your 12 words, timed by the voice.",
            "Only 3 words were heard just as written, so check the times below.",
            "Clipping — 42%",
            "Checking speech recognition — 42%",
            "Downloading · 3.2 · 00:12 left — 42%",
            "Downloading · 3.2 · total size unavailable",
            "Connection lost · 42s captured · reconnecting…",
            "Nothing to clip yet: not enough cached footage before the playhead",
            "Recording failed: Cannot save /v/a.mp4: No space left on device (os error 28)",
            "Nothing was recorded. What was recorded is kept in /v and Cliptera tries again when it starts",
            "no output file was produced: No such file or directory (os error 2)",
            "Not a valid link: it contains spaces",
            "a.mp4 could not be added: it has no video or sound",
            "Export failed: a.mp4 was deleted",
            "Saved a.mp4 · Nobody was found in a part cut out, so its background stays there",
            "3 videos saved",
            "a.cliptera: its folder is no longer there",
            "Couldn't update: The download failed: the connection was lost",
            "Subtitles could not be set up: The download failed: the file arrived damaged",
            "This file isn't supported: it is a still image, not a video.",
            "The name can't contain \"/\"",
            "The name is too long",
        ];
        set(Language::Arabic);
        // Names stay; no other English word is left.
        let english = |text: &str| {
            let text = ["a.mp4", "a_parts", "a.cliptera", "/v", "Cliptera"]
                .iter()
                .fold(translate(text), |text, name| text.replace(name, ""));
            text.bytes().any(|b| b.is_ascii_alphabetic())
        };
        let left: Vec<&str> = said.into_iter().filter(|text| english(text)).collect();
        set(Language::English);
        assert!(left.is_empty(), "not in Arabic: {left:#?}");
    }

    #[test]
    fn what_closing_cancels_is_one_list() {
        let work = |names: &[&str]| {
            let names: Vec<String> = names.iter().map(|name| translate(name)).collect();
            list(&names)
        };
        set(Language::English);
        assert_eq!(work(&["an export"]), "an export");
        assert_eq!(
            work(&["a download", "a clip", "an export"]),
            "a download, a clip and an export"
        );
        set(Language::Arabic);
        assert_eq!(work(&["an export"]), "التصدير");
        assert_eq!(
            work(&["a download", "a clip", "an export"]),
            "التنزيل وقصّ المقطع والتصدير"
        );
        // Each that `AppState::unfinished` names.
        for name in [
            "a download",
            "downloads",
            "a clip",
            "a live clip",
            "a video in Cuts & Subtitles",
            "subtitles",
            "the subtitle setup",
            "an export",
        ] {
            assert_ne!(translate(name), name);
        }
        set(Language::English);
    }

    #[test]
    fn what_a_link_box_says_is_in_arabic() {
        use crate::domain::source::UrlError;
        use crate::services::source::SourceError;
        let text = || "something".to_owned();
        // Every reason a link can't be opened or downloaded, as Download's
        // boxes and the other pages' link fields show it.
        let mut said: Vec<String> = [
            SourceError::InvalidUrl(UrlError::Malformed(text())),
            SourceError::ToolUnavailable(text()),
            SourceError::Launch(text()),
            SourceError::TimedOut(30),
            SourceError::Unsupported(text()),
            SourceError::NotAVideo("playlist".into()),
            SourceError::Unavailable(text()),
            SourceError::NotLive(text()),
            SourceError::NeedsLogin(text()),
            SourceError::Refused(text()),
            SourceError::Network(text()),
            SourceError::Failed {
                exit_code: Some(1),
                message: text(),
            },
            SourceError::InvalidOutput(text()),
            SourceError::Transfer(text()),
        ]
        .iter()
        .map(SourceError::user_message)
        .collect();
        said.extend(
            [
                UrlError::Malformed("invalid domain character".into()),
                UrlError::UnsupportedScheme("ftp".into()),
            ]
            .iter()
            .map(UrlError::user_message),
        );
        said.extend(
            [
                "This is a live stream: record it on the Record page",
                "This video is already downloading in box 2",
                "Instagram sends this video without sound, so there is none to save",
                "The site sends this video without sound, so there is none to save",
                "Three downloads are running; wait for one to end",
                "yt-dlp is required for online download and recording",
                "FFmpeg and ffprobe are required",
            ]
            .map(String::from),
        );
        set(Language::Arabic);
        let english: Vec<&String> = said.iter().filter(|s| translate(s) == **s).collect();
        set(Language::English);
        assert!(english.is_empty(), "not in Arabic: {english:#?}");
    }

    #[test]
    fn speaker_view_is_in_arabic() {
        // Every text on the page.
        let files = [
            include_str!("../../ui/pages/director-page.slint"),
            include_str!("../../ui/components/director-setup.slint"),
            include_str!("../../ui/components/director-preview.slint"),
            include_str!("../../ui/components/director-results.slint"),
            include_str!("../../ui/components/director-timeline.slint"),
        ];
        let texts = files.iter().flat_map(|f| f.split("@tr(\"").skip(1));
        let texts = texts.filter_map(|rest| rest.split('"').next());
        let mut said: Vec<&str> = texts.filter(|text| !text.is_empty()).collect();
        assert!(said.len() > 100);
        // Every text of the results, with a number where one is put in.
        let results = include_str!("bridge/director_results.rs");
        let filled = |text: &str| {
            let mut parts = text.split('{');
            let first = parts.next().unwrap_or_default().to_owned();
            parts.fold(first, |all, part| {
                format!("{all}7{}", part.split_once('}').map_or("", |p| p.1))
            })
        };
        let of_results: Vec<String> = results.split('"').skip(1).step_by(2).map(filled).collect();
        let word = |text: &&String| {
            let words = text.split(|c: char| !c.is_ascii_alphabetic());
            words.into_iter().any(|word| word.len() > 3)
        };
        said.extend(of_results.iter().filter(word).map(String::as_str));
        // What its state says.
        said.extend([
            "Speaker A",
            "Camera 2 · left.mp4",
            "Shot 3, 0:16.0 – 0:24.0",
            "Speaker A and Speaker B speak at once",
            "Speaker A starts to speak",
            "Speaks 24 times, 12:05.3 · 51% of all speech",
            "Speaks once, 0:05.3 · 3% of all speech",
            "Not heard speaking",
            "seen for 0:12.0",
            "Face detection 0.91 · tracking 1.00",
            "Voice separation 0.97 · match 0.57",
            "Their face is known for 62% of what they say",
            "12 more faces were seen only for a moment",
            "Faces known for 2 of 3 speakers",
            "One uncertain part, 0:12.0",
            "33 uncertain parts, 0:56.7 in all",
            "4.8 s",
            "56 of 57 changes",
            "Maybe Speaker B",
            "Confidence: High",
            "In time, by its sound (93% sure)",
            "Not sure when it starts (12%): set it yourself",
            "left.mp4: This video is too short.",
            "left.mp4: This file has no picture. Speaker View needs a video.",
            "left.mp4 was moved or deleted",
            "the video is 3.20 s long and not 4.00 s",
            "Downloading Speaker View (37 MB)",
            "the Speaker View setup",
            "an analysis in Speaker View",
            "a video in Speaker View",
        ]);
        set(Language::Arabic);
        let english: Vec<&&str> = said.iter().filter(|s| translate(s) == ***s).collect();
        let half = translate("left.mp4: This video is too short.");
        set(Language::English);
        assert!(english.is_empty(), "not in Arabic: {english:#?}");
        assert!(!half.contains("video"), "{half}");
    }

    /// The texts between quotes in a Slint file, and whether each is
    /// translated.
    fn texts(file: &str) -> Vec<(bool, &str)> {
        let mut found = Vec::new();
        for line in file.lines() {
            // Files' names, and drawings.
            let line = line.trim_start();
            if ["import ", "export {", "} from", "//", "commands:"]
                .iter()
                .any(|start| line.starts_with(start))
            {
                continue;
            }
            let mut before = "";
            for (at, part) in line.split('"').enumerate() {
                if at % 2 == 1 {
                    if !before.ends_with("@image-url(") {
                        found.push((before.ends_with("@tr("), part));
                    }
                } else if part.contains("//") {
                    break;
                }
                before = part;
            }
        }
        found
    }

    #[test]
    fn every_text_of_the_window_is_in_arabic() {
        // Names, keys and samples, the same in every language.
        const SAME: [&str; 18] = [
            "Cliptera",
            "Cliptera ",
            "Ctrl",
            "Esc",
            "Del",
            "Shift",
            "WATCH THIS",
            "THIS IS HOW IT LOOKS",
            "MAKE IT VIRAL",
            "#RRGGBB",
            "#FFFFFF",
            "my_clip.mp4",
            "English",
            "Go viral",
            "240 MB",
            "monospace",
            " px",
            "px",
        ];
        let mut folders = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui")];
        let (mut read, mut missing) = (0, Vec::new());
        set(Language::Arabic);
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|kind| kind == "slint") {
                    let file = std::fs::read_to_string(&path).unwrap();
                    for (translated, text) in texts(&file) {
                        read += 1;
                        let words = text.split(|c: char| !c.is_ascii_alphabetic());
                        let says = words.into_iter().any(|word| word.len() > 1);
                        let left = !translated || translate(text) == text;
                        if says && left && !SAME.contains(&text) {
                            missing.push((path.file_name().unwrap().to_owned(), text.to_owned()));
                        }
                    }
                }
            }
        }
        set(Language::English);
        assert!(read > 500, "only {read} texts read");
        assert!(missing.is_empty(), "not in Arabic: {missing:#?}");
    }

    #[test]
    fn the_catalogue_reads() {
        let catalogue = Catalogue::parse(ARABIC);
        for template in &catalogue.templates {
            assert!(template.pieces.len() >= 2);
        }
    }
}
