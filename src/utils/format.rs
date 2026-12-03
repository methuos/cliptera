//! Human-readable formatting of media values for display.

use crate::domain::media::Rational;

/// Decimal (SI) units, matching most desktop file managers.
pub fn bytes(value: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    if value < 1_000 {
        return format!("{value} bytes");
    }
    let mut scaled = value as f64;
    let mut unit = 0;
    while scaled >= 1_000.0 && unit < UNITS.len() - 1 {
        scaled /= 1_000.0;
        unit += 1;
    }
    format!("{} {}", three_significant(scaled), UNITS[unit])
}

/// Bits per second, e.g. `4.85 Mb/s`.
pub fn bit_rate(bits_per_second: u64) -> String {
    const UNITS: [&str; 4] = ["b/s", "kb/s", "Mb/s", "Gb/s"];
    let mut scaled = bits_per_second as f64;
    let mut unit = 0;
    while scaled >= 1_000.0 && unit < UNITS.len() - 1 {
        scaled /= 1_000.0;
        unit += 1;
    }
    format!("{} {}", three_significant(scaled), UNITS[unit])
}

/// e.g. `25 fps`, `29.97 fps`.
pub fn frame_rate(rate: Rational) -> String {
    format!("{} fps", trim_decimals(rate.as_f64(), 3))
}

/// e.g. `48 kHz`, `44.1 kHz`.
pub fn sample_rate(hz: u32) -> String {
    if hz >= 1_000 {
        format!("{} kHz", trim_decimals(f64::from(hz) / 1_000.0, 3))
    } else {
        format!("{hz} Hz")
    }
}

/// Prefers ffprobe's layout name (`stereo`, `5.1(side)`), else a count.
pub fn channels(count: Option<u32>, layout: Option<&str>) -> Option<String> {
    match (layout, count) {
        (Some(layout), _) => Some(layout.to_owned()),
        (None, Some(1)) => Some("mono".into()),
        (None, Some(2)) => Some("stereo".into()),
        (None, Some(n)) => Some(format!("{n} channels")),
        (None, None) => None,
    }
}

/// Familiar names for common codecs; unknown codecs keep ffprobe's name.
pub fn codec(name: &str) -> String {
    let pretty = match name {
        "h264" => "H.264",
        "hevc" => "HEVC (H.265)",
        "av1" => "AV1",
        "vp9" => "VP9",
        "vp8" => "VP8",
        "mpeg4" => "MPEG-4 Part 2",
        "mpeg2video" => "MPEG-2",
        "mpeg1video" => "MPEG-1",
        "prores" => "ProRes",
        "dnxhd" => "DNxHD",
        "mjpeg" => "Motion JPEG",
        "theora" => "Theora",
        "wmv3" => "WMV 9",
        "aac" => "AAC",
        "mp3" => "MP3",
        "opus" => "Opus",
        "vorbis" => "Vorbis",
        "flac" => "FLAC",
        "ac3" => "AC-3",
        "eac3" => "E-AC-3",
        "dts" => "DTS",
        "alac" => "ALAC",
        "wmav2" => "WMA",
        other if other.starts_with("pcm_") => return format!("PCM ({})", &other[4..]),
        other => other,
    };
    pretty.to_owned()
}

fn three_significant(value: f64) -> String {
    let decimals = if value >= 100.0 {
        0
    } else if value >= 10.0 {
        1
    } else {
        2
    };
    trim_decimals(value, decimals)
}

fn trim_decimals(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sizes_and_rates() {
        assert_eq!(bytes(512), "512 bytes");
        assert_eq!(bytes(10_570), "10.6 KB");
        assert_eq!(bytes(1_540_000_000), "1.54 GB");
        assert_eq!(bit_rate(84_560), "84.6 kb/s");
        assert_eq!(bit_rate(4_853_000), "4.85 Mb/s");
        assert_eq!(bit_rate(900), "900 b/s");
        assert_eq!(frame_rate(Rational::new(25, 1).unwrap()), "25 fps");
        assert_eq!(
            frame_rate(Rational::new(30_000, 1_001).unwrap()),
            "29.97 fps"
        );
        assert_eq!(sample_rate(48_000), "48 kHz");
        assert_eq!(sample_rate(44_100), "44.1 kHz");
    }

    #[test]
    fn formats_channels_and_codecs() {
        assert_eq!(channels(Some(2), Some("stereo")).as_deref(), Some("stereo"));
        assert_eq!(channels(Some(1), None).as_deref(), Some("mono"));
        assert_eq!(channels(Some(6), None).as_deref(), Some("6 channels"));
        assert_eq!(channels(None, None), None);
        assert_eq!(codec("h264"), "H.264");
        assert_eq!(codec("pcm_s16le"), "PCM (s16le)");
        assert_eq!(codec("somethingnew"), "somethingnew");
    }
}
