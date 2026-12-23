//! What a camera's file is like, from ffprobe.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

use crate::domain::director::synchronization::timecode;
use crate::domain::director::{Camera, Clock, Synced};
use crate::domain::media::Rational;
use crate::infrastructure::process::{self, ProcessSpec};
use crate::services::director::Tools;

const PATIENCE: Duration = Duration::from_secs(60);
/// Nothing can be directed in less.
const SHORTEST: f64 = 1.0;

#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    streams: Vec<Stream>,
    format: Option<Format>,
}

#[derive(Deserialize)]
struct Format {
    duration: Option<String>,
    #[serde(default)]
    tags: HashMap<String, String>,
}

#[derive(Deserialize)]
struct Stream {
    codec_type: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    sample_aspect_ratio: Option<String>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    duration: Option<String>,
    channels: Option<u32>,
    #[serde(default)]
    tags: HashMap<String, String>,
    #[serde(default)]
    disposition: HashMap<String, i64>,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}

#[derive(Deserialize)]
struct SideData {
    rotation: Option<f64>,
}

pub async fn inspect(tools: &Tools, path: &Path) -> Result<Camera, String> {
    let file = tokio::fs::metadata(path).await;
    if !file.is_ok_and(|file| file.is_file()) {
        return Err("The file doesn't exist. It may have been moved or deleted.".into());
    }
    let spec = ProcessSpec::new(&tools.ffprobe)
        .args([
            "-v",
            "error",
            "-of",
            "json",
            "-show_streams",
            "-show_format",
        ])
        .arg(path);
    let out = process::run(&spec, PATIENCE)
        .await
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("This file isn't a video Cliptera can read, or it is damaged.".into());
    }
    let probe: Probe = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("ffprobe returned something unreadable: {e}"))?;
    camera(path, probe)
}

fn camera(path: &Path, probe: Probe) -> Result<Camera, String> {
    let kind = |stream: &Stream, kind: &str| stream.codec_type.as_deref() == Some(kind);
    let cover = |stream: &Stream| stream.disposition.get("attached_pic") == Some(&1);
    let video = probe
        .streams
        .iter()
        .find(|s| kind(s, "video") && !cover(s))
        .ok_or("This file has no picture. Speaker View needs a video.")?;
    let (Some(width @ 1..), Some(height @ 1..)) = (video.width, video.height) else {
        return Err("The size of the picture is unknown.".into());
    };
    let seconds = |text: &Option<String>| text.as_deref().and_then(|t| t.parse::<f64>().ok());
    let duration = probe
        .format
        .as_ref()
        .and_then(|format| seconds(&format.duration))
        .or_else(|| seconds(&video.duration))
        .filter(|duration| duration.is_finite())
        .ok_or("The length of this video is unknown.")?;
    if duration < SHORTEST {
        return Err("This video is too short.".into());
    }
    let rate = [&video.avg_frame_rate, &video.r_frame_rate]
        .into_iter()
        .filter_map(|rate| Rational::parse(rate.as_deref()?))
        .find(|rate| (1.0..=240.0).contains(&rate.as_f64()))
        .or_else(|| Rational::new(25, 1))
        .ok_or("The frame rate is unknown.")?;
    // Pixels that aren't square, and pictures that are to be turned.
    let pixel = video.sample_aspect_ratio.as_deref().and_then(|ratio| {
        let (wide, high) = ratio.split_once(':')?;
        let (wide, high) = (wide.parse::<f64>().ok()?, high.parse::<f64>().ok()?);
        (wide > 0.0 && high > 0.0).then(|| wide / high)
    });
    let wide = (f64::from(width) * pixel.unwrap_or(1.0)).round().max(2.0) as u32;
    let turned = video
        .side_data_list
        .iter()
        .find_map(|side| side.rotation)
        .is_some_and(|by| (by.abs() / 90.0).round() as i64 % 2 == 1);
    let tag = |tags: &HashMap<String, String>, name: &str| {
        let found = tags.iter().find(|(key, _)| key.eq_ignore_ascii_case(name));
        found.map(|(_, value)| value.trim().to_owned())
    };
    let sounds = probe.streams.iter().filter(|s| kind(s, "audio"));
    let sounds = sounds.enumerate().map(|(n, sound)| {
        let known = ["title", "language", "handler_name"];
        let name = known
            .iter()
            .filter_map(|name| tag(&sound.tags, name))
            .find(|name| !name.is_empty() && name != "und" && !name.ends_with("Handler"));
        let channels = match sound.channels {
            Some(1) => " · mono",
            Some(2) | None => "",
            Some(_) => " · surround",
        };
        match name {
            Some(name) => format!("{} · {name}{channels}", n + 1),
            None => format!("{}{channels}", n + 1),
        }
    });
    let sounds = sounds.collect();
    let started = probe
        .streams
        .iter()
        .map(|stream| &stream.tags)
        .chain(probe.format.iter().map(|format| &format.tags))
        .find_map(|tags| tag(tags, "timecode"));
    Ok(Camera {
        id: 0,
        path: path.to_owned(),
        duration,
        size: if turned {
            (height, wide)
        } else {
            (wide, height)
        },
        rate,
        sounds,
        track: 0,
        timecode: started.and_then(|text| timecode(&text, rate.as_f64())),
        clock: Clock::default(),
        synced: Synced::Waiting,
        sync_sure: 0.0,
        enabled: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: &str) -> Result<Camera, String> {
        camera(Path::new("/v/a.mp4"), serde_json::from_str(json).unwrap())
    }

    #[test]
    fn a_camera_s_file_is_understood() {
        let camera = read(
            r#"{"streams": [
                {"codec_type": "video", "width": 1440, "height": 1080,
                 "sample_aspect_ratio": "4:3", "avg_frame_rate": "30000/1001",
                 "tags": {"timecode": "10:00:00;00"}},
                {"codec_type": "audio", "channels": 1, "tags": {"language": "ara"}},
                {"codec_type": "audio", "channels": 2, "tags": {"handler_name": "SoundHandler"}}
            ], "format": {"duration": "61.5"}}"#,
        )
        .unwrap();
        assert_eq!(camera.size, (1920, 1080));
        assert_eq!(camera.sounds, ["1 · ara · mono", "2"]);
        assert!((camera.timecode.unwrap() - 36_000.0).abs() < 0.1);
        assert_eq!(camera.duration, 61.5);
    }

    #[test]
    fn a_phone_held_upright_films_upright() {
        let camera = read(
            r#"{"streams": [{"codec_type": "video", "width": 1920, "height": 1080,
                "avg_frame_rate": "30/1", "side_data_list": [{"rotation": -90}]}],
                "format": {"duration": "5"}}"#,
        );
        assert_eq!(camera.unwrap().size, (1080, 1920));
    }

    #[test]
    fn what_is_no_video_is_refused_with_a_reason() {
        let cover = r#"{"streams": [{"codec_type": "audio"},
            {"codec_type": "video", "width": 500, "height": 500,
             "disposition": {"attached_pic": 1}}], "format": {"duration": "60"}}"#;
        assert!(read(cover).unwrap_err().contains("no picture"));
        let short = r#"{"streams": [{"codec_type": "video", "width": 2, "height": 2}],
            "format": {"duration": "0.2"}}"#;
        assert!(read(short).unwrap_err().contains("too short"));
        let unknown = r#"{"streams": [{"codec_type": "video", "width": 2, "height": 2}]}"#;
        assert!(read(unknown).unwrap_err().contains("length"));
    }
}
