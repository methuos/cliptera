//! The window's language for what Rust writes into it: statuses, notes and
//! messages. The Slint files' own strings are translated by Slint, from the
//! same catalogue, `i18n/ar/LC_MESSAGES/cliptera.po`.
//!
//! A message made with `format!` is found by its template: `{}` in an
//! entry's English stands for any text, and `{0}`, `{1}`… in its Arabic for
//! the first, second… of them, themselves translated when the catalogue has
//! them. What the catalogue doesn't have is shown as it is.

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
        for template in &self.templates {
            if let Some(parts) = matches(&template.pieces, text) {
                let parts: Vec<String> = parts
                    .iter()
                    .map(|part| {
                        self.exact
                            .get(*part)
                            .cloned()
                            .unwrap_or_else(|| (*part).to_owned())
                    })
                    .collect();
                return fill(&template.arabic, &parts);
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

/// The Arabic with `{0}`, `{1}`… or, in order, `{}` filled in.
fn fill(arabic: &str, parts: &[String]) -> String {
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
        let index = if inside.is_empty() {
            next += 1;
            Some(next - 1)
        } else {
            inside.parse::<usize>().ok()
        };
        match index.and_then(|i| parts.get(i)) {
            Some(part) => out.push_str(part),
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
        // As Edit's export and Convey write them, percent and time left.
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
            "a video in Convey",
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
    fn the_catalogue_reads() {
        let catalogue = Catalogue::parse(ARABIC);
        for template in &catalogue.templates {
            assert!(template.pieces.len() >= 2);
        }
    }
}
