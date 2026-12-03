//! Parses FFmpeg's machine-readable `-progress pipe:1` output: one
//! `key=value` pair per line, repeated in blocks that end with
//! `progress=continue` or `progress=end`.

pub(crate) struct ProgressLine;

impl ProgressLine {
    /// If `line` is an `out_time_us=`/`out_time_ms=` key, returns the
    /// position in microseconds. FFmpeg prints both, and despite its name the
    /// second one is in microseconds too.
    pub(crate) fn parse(line: &str) -> Option<u64> {
        line.strip_prefix("out_time_us=")
            .or_else(|| line.strip_prefix("out_time_ms="))?
            .trim()
            .parse()
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_microseconds_directly() {
        assert_eq!(ProgressLine::parse("out_time_us=1500000"), Some(1_500_000));
    }

    #[test]
    fn the_key_named_milliseconds_is_in_microseconds() {
        assert_eq!(ProgressLine::parse("out_time_ms=1500000"), Some(1_500_000));
    }

    #[test]
    fn ignores_unrelated_keys() {
        assert_eq!(ProgressLine::parse("frame=42"), None);
        assert_eq!(ProgressLine::parse("progress=continue"), None);
        assert_eq!(ProgressLine::parse("out_time_us=notanumber"), None);
    }
}
