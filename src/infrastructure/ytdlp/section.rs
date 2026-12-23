//! How the FFmpeg that yt-dlp starts makes a clip of an online video.
//!
//! An exact cut takes encoding. Left to itself, that FFmpeg reads and
//! encodes on the processor, with every core busy for minutes on a 4K video,
//! so yt-dlp is told how to do it: all on the graphics card where that works,
//! which leaves the processor nearly idle.

use std::path::Path;

use crate::infrastructure::encoder::{VideoEncoder, WEBM_ARGS};
use crate::infrastructure::process::ProcessSpec;

/// The best resolution, then the best frame rate, as yt-dlp chooses by
/// itself, but VP9 before AV1: only recent graphics cards read AV1, and it
/// costs a processor over four times as much. `source` is how YouTube marks
/// streams that may be damaged, which come last whatever their codec.
const LIGHT_TO_READ: &str = "lang,quality,res,fps,hdr:12,source,vcodec:vp9.2";

/// What yt-dlp says when its FFmpeg failed, rather than the site.
const FFMPEG_FAILED: &str = "ffmpeg exited with code";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Way {
    encoder: VideoEncoder,
    /// The card reads the video too, and the processor never sees a picture.
    card_reads: bool,
}

impl Way {
    pub fn processor() -> Self {
        Self {
            encoder: VideoEncoder::Processor,
            card_reads: false,
        }
    }

    /// The ways to make `output`, the lightest first: each is for what the
    /// one before it can't do. `falls_back` ends them with the processor.
    ///
    /// `upright` is whether the site is known to send its videos the right
    /// way up. A card doesn't turn what it reads, as phones' videos need, and
    /// FFmpeg 6 then forgets that they do.
    pub fn all(
        encoder: &VideoEncoder,
        falls_back: bool,
        upright: bool,
        output: &Path,
    ) -> Vec<Self> {
        if muxer(output) == Some("webm") || !encoder.on_card() {
            return vec![Self::processor()];
        }
        let on_card = |card_reads| Self {
            encoder: encoder.clone(),
            card_reads,
        };
        let mut ways = Vec::new();
        if upright && encoder.reading_args().is_some() {
            ways.push(on_card(true));
        }
        ways.push(on_card(false));
        if falls_back {
            ways.push(Self::processor());
        }
        ways
    }

    pub fn describe(&self) -> String {
        let reads = if self.card_reads {
            ", which reads it"
        } else {
            ""
        };
        format!("{}{reads}", self.encoder.describe())
    }

    /// Adds the way to a yt-dlp command that makes `output`. `again` says
    /// that the clip is encoded once more afterwards, so it is kept finer.
    ///
    /// yt-dlp splits these options at spaces; none of them holds one.
    pub fn apply(&self, spec: ProcessSpec, output: &Path, again: bool) -> ProcessSpec {
        let (mut before, mut after) = (self.encoder.global_args(), Vec::new());
        let mut filter = self.encoder.upload();
        let mut codec = match again {
            true => self.encoder.codec_args(),
            false => self.encoder.online_codec_args(),
        };
        if let Some((reading, card_filter)) =
            self.encoder.reading_args().filter(|_| self.card_reads)
        {
            before = reading;
            filter = card_filter;
            // The pictures stay on the card, in the card's own format.
            if let Some(at) = codec.iter().position(|arg| arg == "-pix_fmt") {
                codec.drain(at..at + 2);
            }
        }
        let muxer = muxer(output);
        if muxer == Some("webm") {
            after.extend(WEBM_ARGS.iter().map(|arg| (*arg).to_owned()));
        } else {
            if let Some(filter) = filter {
                after.extend(["-vf".to_owned(), filter.to_owned()]);
            }
            after.extend(codec);
            after.extend(["-c:a", "aac", "-b:a", "192k"].map(str::to_owned));
        }
        // yt-dlp writes the site's container first and changes it later; what
        // is encoded here may not fit into that one.
        if let Some(muxer) = muxer {
            after.extend(["-f".to_owned(), muxer.to_owned()]);
        }
        let mut spec = spec.args(["--format-sort", LIGHT_TO_READ]);
        if !before.is_empty() {
            // The video comes first, its sound may follow as a second input.
            spec = spec
                .arg("--downloader-args")
                .arg(format!("ffmpeg_i1:{}", before.join(" ")));
        }
        spec.arg("--downloader-args")
            .arg(format!("ffmpeg_o:{}", after.join(" ")))
            .in_background()
    }
}

/// Whether another way may do better after `error`.
pub fn another_may_work(error: &str) -> bool {
    error.contains(FFMPEG_FAILED)
}

/// FFmpeg's name for the container of `output`.
fn muxer(output: &Path) -> Option<&'static str> {
    let extension = output.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "mp4" => "mp4",
        "mkv" => "matroska",
        "mov" => "mov",
        "webm" => "webm",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// What yt-dlp is given for its FFmpeg, before the input and after it.
    fn given(way: &Way, output: &str, again: bool) -> (Option<String>, String) {
        let spec = way.apply(ProcessSpec::new("yt-dlp"), Path::new(output), again);
        assert!(spec.in_background);
        let find = |key: &str| {
            spec.args
                .iter()
                .find_map(|arg| arg.to_str()?.strip_prefix(key).map(str::to_owned))
        };
        (find("ffmpeg_i1:"), find("ffmpeg_o:").unwrap())
    }

    #[test]
    fn the_lightest_way_comes_first_and_the_processor_last() {
        let vaapi = VideoEncoder::Vaapi(PathBuf::from("/dev/dri/renderD128"));
        for card in [VideoEncoder::Nvenc, vaapi] {
            let ways = Way::all(&card, true, true, Path::new("clip.mp4"));
            assert_eq!(ways.len(), 3);
            assert!(ways[0].card_reads && !ways[1].card_reads);
            assert_eq!(ways[1].encoder, card);
            assert_eq!(ways[2], Way::processor());
            assert_eq!(
                Way::all(&card, false, true, Path::new("clip.mp4")),
                ways[..2]
            );
        }
        // It may have to be turned.
        let ways = Way::all(&VideoEncoder::Nvenc, true, false, Path::new("clip.mp4"));
        assert_eq!(ways.len(), 2);
        assert!(!ways[0].card_reads);
        // Reading on these isn't known to work.
        let ways = Way::all(&VideoEncoder::Amf, true, true, Path::new("clip.mov"));
        assert_eq!(ways.len(), 2);
        assert!(!ways[0].card_reads);
        for (encoder, output) in [
            (VideoEncoder::Processor, "clip.mp4"),
            (VideoEncoder::Nvenc, "clip.webm"),
        ] {
            let ways = Way::all(&encoder, true, true, Path::new(output));
            assert_eq!(ways, [Way::processor()]);
        }
    }

    #[test]
    fn pictures_the_card_read_stay_on_it() {
        let ways = Way::all(&VideoEncoder::Nvenc, true, true, Path::new("clip.mp4"));
        let (before, after) = given(&ways[0], "clip.mp4", false);
        assert_eq!(before.unwrap(), "-hwaccel cuda -hwaccel_output_format cuda");
        assert!(after.starts_with("-c:v h264_nvenc"));
        assert!(after.contains("-cq 26") && !after.contains("-pix_fmt"));
        assert!(after.ends_with("-c:a aac -b:a 192k -f mp4"));
        let (before, after) = given(&ways[1], "clip.mp4", false);
        assert_eq!(before, None);
        assert!(after.contains("-pix_fmt yuv420p"));

        let vaapi = VideoEncoder::Vaapi(PathBuf::from("/dev/dri/renderD128"));
        let ways = Way::all(&vaapi, true, true, Path::new("clip.mkv"));
        let (before, after) = given(&ways[0], "clip.mkv", false);
        assert!(before
            .unwrap()
            .contains("-hwaccel_device /dev/dri/renderD128"));
        assert!(after.starts_with("-vf scale_vaapi=format=nv12 -c:v h264_vaapi"));
        assert!(after.ends_with("-f matroska"));
        let (before, after) = given(&ways[1], "clip.mkv", false);
        assert_eq!(before.unwrap(), "-vaapi_device /dev/dri/renderD128");
        assert!(after.starts_with("-vf format=nv12,hwupload -c:v h264_vaapi"));
    }

    #[test]
    fn a_clip_that_is_encoded_again_is_kept_finer() {
        let (_, once) = given(&Way::processor(), "clip.mp4", false);
        let (_, twice) = given(&Way::processor(), "clip.mp4", true);
        assert!(once.contains("-preset veryfast -crf 20"));
        assert!(twice.contains("-preset veryfast -crf 18"));
    }

    #[test]
    fn webm_gets_what_it_can_hold() {
        let (before, after) = given(&Way::processor(), "clip.WEBM", false);
        assert_eq!(before, None);
        assert!(after.contains("libvpx-vp9") && after.contains("libopus"));
        assert!(after.ends_with("-f webm") && !after.contains("h264"));
    }

    #[test]
    fn only_what_ffmpeg_failed_is_tried_another_way() {
        assert!(another_may_work(
            "Media tool failed (exit status: 1): ERROR: ffmpeg exited with code 69"
        ));
        assert!(!another_may_work(
            "Media tool failed (exit status: 1): ERROR: [youtube] x: Video unavailable"
        ));
    }
}
