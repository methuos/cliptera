//! Feedback on a beta: where it goes and what the report starts with.

use std::fmt::Write as _;

/// The GitHub repository Cliptera is published from, as `owner/name`.
pub const REPOSITORY: &str = "methuos/cliptera";

/// For testers without a GitHub account.
pub const ADDRESS: &str = "davemonson6@gmail.com";

/// The issue form testers fill in (`.github/ISSUE_TEMPLATE`).
const FORM: &str = "beta-feedback.yml";

/// A version as people read it: `0.1.0-beta.1` is "0.1.0 Beta 1".
pub fn version_label(version: &str) -> String {
    let Some((number, stage)) = version.split_once('-') else {
        return version.to_owned();
    };
    let (name, count) = stage.split_once('.').unwrap_or((stage, ""));
    let mut letters = name.chars();
    let name: String = letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default();
    [number, name.as_str(), count]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A system as people name it. `os` and `arch` are Rust's names
/// (`windows`, `x86_64`).
pub fn system_label(os: &str, arch: &str) -> String {
    let system = match os {
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    format!("{system} {arch}")
}

/// The feedback form on GitHub, with which Cliptera, on which system,
/// already filled in.
pub fn form_link(version: &str, os: &str, arch: &str) -> String {
    format!(
        "https://github.com/{REPOSITORY}/issues/new?template={FORM}&version={}&system={}",
        encode(&format!("{} ({version})", version_label(version))),
        encode(&system_label(os, arch)),
    )
}

/// Percent-encodes everything but the characters that are safe anywhere in
/// a link, so no program reads a space, `&` or line break as its own.
fn encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_read_as_people_say_them() {
        assert_eq!(version_label("0.1.0-beta.1"), "0.1.0 Beta 1");
        assert_eq!(version_label("0.1.0-beta.1.1"), "0.1.0 Beta 1.1");
        assert_eq!(version_label("0.1.0-beta.1.2"), "0.1.0 Beta 1.2");
        assert_eq!(version_label("0.2.0-alpha.3"), "0.2.0 Alpha 3");
        assert_eq!(version_label("1.0.0-rc"), "1.0.0 Rc");
        assert_eq!(version_label("1.0.0"), "1.0.0");
    }

    #[test]
    fn the_form_says_which_cliptera_it_is_about() {
        let link = form_link("0.1.0-beta.1", "windows", "x86_64");
        assert_eq!(
            link,
            "https://github.com/methuos/cliptera/issues/new?template=beta-feedback.yml\
             &version=0.1.0%20Beta%201%20%280.1.0-beta.1%29&system=Windows%20x86_64"
        );
        // One link, read the same by every browser and shell.
        assert!(!link.contains([' ', '\n', '\r', '"']), "{link}");
    }

    #[test]
    fn other_systems_keep_their_names() {
        assert_eq!(system_label("linux", "aarch64"), "Linux aarch64");
        assert_eq!(system_label("freebsd", "x86_64"), "freebsd x86_64");
    }
}
