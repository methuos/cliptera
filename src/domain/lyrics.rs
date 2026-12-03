//! Lyrics and scripts as they are pasted from a web page: the lines that are
//! sung, without what the page itself adds. Pure text.

/// What a pasted text says once the page's own text is taken out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sung {
    /// The lines that are sung, as pasted.
    pub text: String,
    /// What was taken out, in order.
    pub left_out: Vec<String>,
}

/// The lines of `text` that are sung: without section names such as
/// `[Chorus]`, a lyrics site's suggestions ("You might also like" and the
/// songs after it), its heading, credits and buttons. `artist`, the singer's
/// name when the video's title gives it, helps tell the suggestions. What the
/// page only names is sung in full: a chorus again under its name alone, and
/// a line marked "(x2)" twice.
pub fn sung(text: &str, artist: Option<&str>) -> Sung {
    let lines: Vec<&str> = text.lines().collect();
    let mut kept: Vec<String> = Vec::new();
    let mut left_out = Vec::new();
    let mut sections = Sections::default();
    let mut i = 0;
    while i < lines.len() {
        let (line, labels) = without_labels(lines[i]);
        let labelled = !labels.is_empty();
        if let Some(label) = labels.last() {
            sections.begin(label, &mut kept);
        }
        left_out.extend(labels);
        let line = line.trim();
        let begun = kept.iter().any(|l| !l.is_empty());
        if line.is_empty() {
            // A line of its own between verses; a section name leaves none.
            if !labelled {
                kept.push(String::new());
            }
            i += 1;
        } else if folded(line).ends_with("you might also like") {
            let end = suggestions_end(&lines, i + 1, artist);
            left_out.extend(
                lines[i..end]
                    .iter()
                    .map(|l| l.trim().to_owned())
                    .filter(|l| !l.is_empty()),
            );
            i = end;
        } else if folded(line) == "translations" {
            left_out.push(line.to_owned());
            i += 1;
            while i < lines.len() && is_language(lines[i].trim()) {
                left_out.push(lines[i].trim().to_owned());
                i += 1;
            }
        } else if is_page_text(line, begun) {
            left_out.push(line.to_owned());
            i += 1;
        } else {
            let (line, times) = repeated(line);
            match (line.is_empty(), kept.iter().rev().find(|l| !l.is_empty())) {
                // "(x2)" on a line of its own: the line before, again.
                (true, Some(before)) => {
                    let before = before.clone();
                    kept.extend(std::iter::repeat_n(before, times - 1));
                }
                (true, None) => left_out.push(lines[i].trim().to_owned()),
                (false, _) => kept.extend(std::iter::repeat_n(line.to_owned(), times)),
            }
            i += 1;
        }
    }
    sections.end(&mut kept);
    // A site's button can stick to the last line: `…your own"15Embed`.
    if let Some(last) = kept.iter_mut().rev().find(|l| !l.is_empty()) {
        if let Some(cut) = embed_at(last) {
            left_out.push(last[cut..].to_owned());
            last.truncate(cut);
            let trimmed = last.trim_end().len();
            last.truncate(trimmed);
        }
    }
    Sung {
        text: kept.join("\n").trim().to_owned(),
        left_out,
    }
}

/// The sections of a song as a lyrics page names them, to sing again one
/// that is named without its words.
#[derive(Default)]
struct Sections {
    /// Each name met, with its lines the first time.
    known: Vec<(String, Vec<String>)>,
    /// The one being read: its name and where its lines begin.
    open: Option<(String, usize)>,
}

impl Sections {
    fn begin(&mut self, label: &str, kept: &mut Vec<String>) {
        self.end(kept);
        // "[Chorus: Maynard James Keenan]" is the chorus.
        let name = label.trim_matches(['[', ']']);
        let name = name.split(':').next().unwrap_or(name);
        self.open = Some((folded(name), kept.len()));
    }

    fn end(&mut self, kept: &mut Vec<String>) {
        let Some((name, from)) = self.open.take() else {
            return;
        };
        let lines: Vec<String> = kept[from..]
            .iter()
            .filter(|l| !l.is_empty())
            .cloned()
            .collect();
        let before = self.known.iter().find(|(known, _)| *known == name);
        match (lines.is_empty(), before) {
            (true, Some((_, words))) => {
                kept.splice(from..from, words.iter().cloned());
            }
            (false, None) => self.known.push((name, lines)),
            _ => {}
        }
    }
}

/// A line without the "(x2)" at its end that asks for it to be sung again,
/// and how many times it is sung.
fn repeated(line: &str) -> (&str, usize) {
    let (rest, last) = match line.rsplit_once(char::is_whitespace) {
        Some((rest, last)) => (rest.trim_end(), last),
        None => ("", line),
    };
    let bracketed = last.starts_with('(') && last.ends_with(')');
    let mark = last.trim_matches(['(', ')']).to_lowercase();
    let count = mark
        .strip_prefix(['x', '×'])
        .or_else(|| mark.strip_suffix(['x', '×']))
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|n| (2..=9).contains(n));
    match count {
        // A word of its own, or marked off: "Doomed x2", "(x2)".
        Some(n) if bracketed || !rest.is_empty() => (rest, n),
        _ => (line, 1),
    }
}

/// The singer, from a video's title such as "A Perfect Circle - The Doomed
/// [Official Video]".
pub fn artist(title: &str) -> Option<&str> {
    let (artist, _) = [" - ", " – ", " — "]
        .iter()
        .find_map(|dash| title.split_once(dash))?;
    let artist = artist.trim();
    let words = artist.split_whitespace().count();
    (1..=6).contains(&words).then_some(artist)
}

fn folded(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

/// The line without its `[section names]`, and the names.
fn without_labels(line: &str) -> (String, Vec<String>) {
    let mut rest = String::with_capacity(line.len());
    let mut labels = Vec::new();
    let mut from = 0;
    while let Some(open) = line[from..].find('[').map(|at| from + at) {
        let Some(close) = line[open..].find(']').map(|at| open + at) else {
            break;
        };
        rest.push_str(&line[from..open]);
        labels.push(line[open..=close].to_owned());
        from = close + 1;
    }
    rest.push_str(&line[from..]);
    (rest, labels)
}

/// Where a lyrics site's suggestions that begin at line `from` end: up to
/// six songs, each a title and then its singer. The video's singer, or a
/// name of two words or more given for two songs and found nowhere else,
/// tells them; a song by another singer between two such is one of them too.
fn suggestions_end(lines: &[&str], from: usize, artist: Option<&str>) -> usize {
    let filled: Vec<usize> = (from..lines.len())
        .filter(|&i| !lines[i].trim().is_empty())
        .take(12)
        .collect();
    let line = |k: usize| filled.get(k).map(|&i| folded(lines[i]));
    let short = |text: &str, most: usize| text.split_whitespace().count() <= most;
    // The songs: a short title and a short name each.
    let mut songs: Vec<String> = Vec::new();
    while songs.len() < 6 {
        let k = songs.len();
        let (Some(title), Some(by)) = (line(2 * k), line(2 * k + 1)) else {
            break;
        };
        if !short(&title, 8) || !short(&by, 5) {
            break;
        }
        songs.push(by);
    }
    // A singer, not a line of the song: said nowhere else in the text.
    let elsewhere = |name: &str| {
        let block = filled.get(2 * songs.len()).copied().unwrap_or(lines.len());
        (0..lines.len())
            .filter(|&i| i < from || i >= block)
            .any(|i| folded(lines[i]) == name)
    };
    let artist = artist.map(folded);
    let last = (0..songs.len()).rev().find(|&k| {
        let by = songs[k].as_str();
        let named_twice = songs.iter().filter(|other| *other == by).count() > 1;
        artist.as_deref() == Some(by)
            || (named_twice && by.split_whitespace().count() > 1 && !elsewhere(by))
    });
    match last {
        Some(k) => filled[2 * k + 1] + 1,
        None => from,
    }
}

/// A lyrics page's heading, credits or buttons: never sung.
fn is_page_text(line: &str, begun: bool) -> bool {
    let line = folded(line);
    let digits = line.trim_start_matches(|c: char| c.is_ascii_digit()).trim();
    let starts = [
        "source:",
        "songwriters:",
        "songwriter:",
        "writer(s):",
        "writers:",
        "lyrics powered by",
        "lyrics licensed",
        "lyrics provided by",
        "lyrics ©",
        "get tickets as low as",
        "submit corrections",
    ];
    matches!(digits, "contributor" | "contributors" | "embed")
        || matches!(line.as_str(), "read more" | "lyrics" | "romanization")
        || starts.iter().any(|start| line.starts_with(start))
        || (line.starts_with("see ") && line.ends_with(" live"))
        // "The Doomed Lyrics", before the first line.
        || (!begun && line.ends_with(" lyrics"))
}

fn is_language(line: &str) -> bool {
    const LANGUAGES: &[&str] = &[
        "english",
        "español",
        "português",
        "français",
        "deutsch",
        "italiano",
        "русский",
        "русский (russian)",
        "türkçe",
        "polski",
        "nederlands",
        "svenska",
        "česky",
        "română",
        "magyar",
        "ελληνικά",
        "العربية",
        "فارسی",
        "עברית",
        "日本語",
        "한국어",
        "中文",
        "українська",
        "srpski",
        "hrvatski",
        "dansk",
        "norsk",
        "suomi",
        "tiếng việt",
        "bahasa indonesia",
        "हिन्दी",
        "romanization",
    ];
    LANGUAGES.contains(&folded(line).as_str())
}

/// Where a site's "Embed" button stuck to the end of `line` begins.
fn embed_at(line: &str) -> Option<usize> {
    let before = line.strip_suffix("Embed")?;
    let start = before.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    // A word that ends in "embed" is not the button, a number before it is.
    let glued = before.len() > start || before.is_empty();
    glued.then_some(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lyrics_page_leaves_only_what_is_sung() {
        let pasted = "4 Contributors\nTranslations\nEspañol\nThe Doomed Lyrics\n[Verse 1]\n\
             Behold a new Christ\nBehold the same old horde\n\n[Chorus: Maynard]\n\
             Blessed are the rich\nYou might also like\nDisillusioned\nA Perfect Circle\n\
             TalkTalk\nA Perfect Circle\nFinancial Domination\nA Perfect Circle\n\
             [Verse 2]\nBehold the same new beginning\nYou're on your own\"15Embed";
        let sung = sung(pasted, Some("A Perfect Circle"));
        assert_eq!(
            sung.text,
            "Behold a new Christ\nBehold the same old horde\n\nBlessed are the rich\n\
             Behold the same new beginning\nYou're on your own\""
        );
        assert_eq!(
            sung.left_out,
            [
                "4 Contributors",
                "Translations",
                "Español",
                "The Doomed Lyrics",
                "[Verse 1]",
                "[Chorus: Maynard]",
                "You might also like",
                "Disillusioned",
                "A Perfect Circle",
                "TalkTalk",
                "A Perfect Circle",
                "Financial Domination",
                "A Perfect Circle",
                "[Verse 2]",
                "15Embed",
            ]
        );
    }

    #[test]
    fn suggestions_by_another_singer_go_too() {
        let pasted = "All doomed\nYou might also like\nDisillusioned\nA Perfect Circle\n\
             TalkTalk\nA Perfect Circle\nFinancial Domination\nThe Fibonacci Fellas\n\
             The Outsider\nA Perfect Circle\nBehold a new Christ\nBehold the same old horde";
        let sung = sung(pasted, Some("A Perfect Circle"));
        assert_eq!(
            sung.text,
            "All doomed\nBehold a new Christ\nBehold the same old horde"
        );
        assert_eq!(sung.left_out.len(), 9);
        // Without the title, the singer named twice tells them.
        let sung = super::sung(pasted, None);
        assert_eq!(
            sung.text,
            "All doomed\nBehold a new Christ\nBehold the same old horde"
        );
    }

    #[test]
    fn a_line_sung_again_is_not_taken_for_a_singer() {
        // Only the heading goes: "Doomed" is sung, here and further on.
        let pasted = "You might also like\nThe poor\nDoomed\nThe meek\nDoomed\nAll doomed\nDoomed";
        let sung = sung(pasted, None);
        assert_eq!(
            sung.text,
            "The poor\nDoomed\nThe meek\nDoomed\nAll doomed\nDoomed"
        );
    }

    #[test]
    fn suggestions_are_known_by_their_singer() {
        // Another singer's songs, each named once: the singer said twice.
        let pasted =
            "One line\nYou might also like\nSong A\nOther Band\nSong B\nOther Band\nNext line";
        assert_eq!(sung(pasted, None).text, "One line\nNext line");
        // The video's singer, named once.
        let pasted = "One line\nYou might also like\nSong A\nThe Singer\nNext line";
        assert_eq!(sung(pasted, Some("the singer")).text, "One line\nNext line");
        // Unknown songs are not guessed at: only the heading goes.
        let pasted = "One line\nYou might also like\nNext line\nAnd the one after";
        let sung = sung(pasted, None);
        assert_eq!(sung.text, "One line\nNext line\nAnd the one after");
        assert_eq!(sung.left_out, ["You might also like"]);
    }

    #[test]
    fn sung_words_are_never_taken_for_the_page() {
        let pasted = "I see you live\nLyrics of love\nSee you tonight\nI embed\nEmbed";
        let sung = sung(pasted, None);
        assert_eq!(
            sung.text,
            "I see you live\nLyrics of love\nSee you tonight\nI embed"
        );
        assert_eq!(sung.left_out, ["Embed"]);
        // Brackets that aren't closed are words.
        assert_eq!(super::sung("a [b c", None).text, "a [b c");
        let arabic = "أنا رايح عالبيت\n[Chorus]\nهلأ استناني";
        assert_eq!(
            super::sung(arabic, None).text,
            "أنا رايح عالبيت\nهلأ استناني"
        );
    }

    #[test]
    fn what_the_page_only_names_is_sung_in_full() {
        let pasted = "[Chorus]\nBlessed are the rich\nBlessed are the wrathful\n\n[Verse 1]\n\
                      One line\n\n[Chorus: Maynard]\n\n[Instrumental]\n[Outro]\nDoomed (x2)\n\
                      All doomed x3\n(x2)\nI got 2x the love";
        let sung = sung(pasted, None);
        assert_eq!(
            sung.text,
            "Blessed are the rich\nBlessed are the wrathful\n\nOne line\n\n\
             Blessed are the rich\nBlessed are the wrathful\n\nDoomed\nDoomed\n\
             All doomed\nAll doomed\nAll doomed\nAll doomed\nI got 2x the love"
        );
        // A chorus written out again stays as written.
        let pasted = "[Chorus]\nOne\n[Chorus]\nTwo";
        assert_eq!(super::sung(pasted, None).text, "One\nTwo");
    }

    #[test]
    fn the_singer_comes_from_the_title() {
        let title = "A Perfect Circle - The Doomed [Official Video] [SDvfbvuJtS8]";
        assert_eq!(artist(title), Some("A Perfect Circle"));
        assert_eq!(artist("Fairuz – Kifak Inta"), Some("Fairuz"));
        assert_eq!(artist("my stream, it's [live]; 1"), None);
    }
}
