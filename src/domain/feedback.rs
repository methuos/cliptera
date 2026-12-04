//! Feedback: where it goes and what the report starts with.

use std::fmt::Write as _;

/// The GitHub repository Cliptera is published from, as `owner/name`.
pub const REPOSITORY: &str = "methuos/cliptera";

/// For people without a GitHub account.
pub const ADDRESS: &str = "davemonson6@gmail.com";

/// The issue form the app opens (`.github/ISSUE_TEMPLATE`).
const FORM: &str = "bug-report.yml";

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
        encode(version),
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
    fn the_form_says_which_cliptera_it_is_about() {
        let link = form_link("0.1.0", "windows", "x86_64");
        assert_eq!(
            link,
            "https://github.com/methuos/cliptera/issues/new?template=bug-report.yml\
             &version=0.1.0&system=Windows%20x86_64"
        );
        // A pre-release keeps its full version.
        assert!(form_link("0.2.0-rc.1", "linux", "x86_64").contains("&version=0.2.0-rc.1&"));
        // One link, read the same by every browser and shell.
        assert!(!link.contains([' ', '\n', '\r', '"']), "{link}");
    }

    #[test]
    fn other_systems_keep_their_names() {
        assert_eq!(system_label("linux", "aarch64"), "Linux aarch64");
        assert_eq!(system_label("freebsd", "x86_64"), "freebsd x86_64");
    }
}
