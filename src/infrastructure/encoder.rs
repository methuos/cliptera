//! The video encoder exports use. The graphics card's, where one works, makes
//! exports several times faster and leaves the processor free; elsewhere
//! libx264 encodes on the processor.
//!
//! Which encoder of the card works is found once per run, by encoding a
//! second of test picture, and then kept. An export the card fails is made
//! again on the processor, which is then used until Cliptera starts again.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use tokio::process::Command;

use super::process::ProcessSpec;
use crate::services::encoding;

/// What the test found, and with which FFmpeg.
static FOUND: Mutex<Option<(PathBuf, VideoEncoder)>> = Mutex::new(None);
/// A test encode that takes longer than this counts as not working.
const TEST_LIMIT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoEncoder {
    /// libx264.
    Processor,
    /// NVIDIA cards.
    Nvenc,
    /// Intel graphics on Windows.
    Qsv,
    /// AMD cards on Windows.
    Amf,
    /// Intel and AMD graphics on Linux, through this render node.
    Vaapi(PathBuf),
}

/// VP9 and Opus for WebM, which holds neither H.264 nor AAC. The processor
/// encodes them.
pub const WEBM_ARGS: &[&str] = &[
    "-c:v",
    "libvpx-vp9",
    "-crf",
    "28",
    "-b:v",
    "0",
    "-deadline",
    "realtime",
    "-cpu-used",
    "5",
    "-row-mt",
    "1",
    "-pix_fmt",
    "yuv420p",
    "-c:a",
    "libopus",
    "-b:a",
    "160k",
];

impl VideoEncoder {
    /// Options for the whole command; they go before its inputs.
    pub fn global_args(&self) -> Vec<String> {
        match self {
            Self::Vaapi(device) => vec![
                "-vaapi_device".into(),
                device.to_string_lossy().into_owned(),
            ],
            _ => Vec::new(),
        }
    }

    /// The filter that hands the frames to the card, last in the video's
    /// chain.
    pub fn upload(&self) -> Option<&'static str> {
        matches!(self, Self::Vaapi(_)).then_some("format=nv12,hwupload")
    }

    /// The encoder and its quality: about what libx264 makes at CRF 18.
    pub fn codec_args(&self) -> Vec<String> {
        let args: &[&str] = match self {
            Self::Processor => &[
                "-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p",
            ],
            Self::Nvenc => &[
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p5",
                "-tune",
                "hq",
                "-rc",
                "vbr",
                "-cq",
                "19",
                "-b:v",
                "0",
                "-profile:v",
                "high",
                "-pix_fmt",
                "yuv420p",
            ],
            Self::Qsv => &[
                "-c:v",
                "h264_qsv",
                "-preset",
                "medium",
                "-global_quality",
                "20",
                "-pix_fmt",
                "nv12",
            ],
            Self::Amf => &[
                "-c:v", "h264_amf", "-quality", "balanced", "-rc", "cqp", "-qp_i", "18", "-qp_p",
                "20", "-qp_b", "22", "-pix_fmt", "yuv420p",
            ],
            Self::Vaapi(_) => &["-c:v", "h264_vaapi", "-rc_mode", "CQP", "-qp", "20"],
        };
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    /// For a file about half as large that still looks good.
    pub fn small_codec_args(&self) -> Vec<String> {
        self.coarser_codec_args(6)
    }

    /// For a clip of an online video, which its site has already compressed:
    /// as good and as large as libx264 makes it at its own settings (medium,
    /// CRF 23), measured on 4K.
    pub fn online_codec_args(&self) -> Vec<String> {
        self.coarser_codec_args(match self {
            Self::Nvenc => 7,
            Self::Processor => 2,
            _ => 0,
        })
    }

    /// How the card reads the video too and keeps its pictures, so that the
    /// processor never touches them: the options before the input, and the
    /// filter that then stands in for `upload`. `None` where that isn't
    /// known to work. What a card can't read this way ends with an error.
    pub fn reading_args(&self) -> Option<(Vec<String>, Option<&'static str>)> {
        let args = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect();
        match self {
            Self::Nvenc => Some((
                args(&["-hwaccel", "cuda", "-hwaccel_output_format", "cuda"]),
                None,
            )),
            Self::Vaapi(device) => Some((
                args(&[
                    "-hwaccel",
                    "vaapi",
                    "-hwaccel_device",
                    &device.to_string_lossy(),
                    "-hwaccel_output_format",
                    "vaapi",
                ]),
                Some("scale_vaapi=format=nv12"),
            )),
            _ => None,
        }
    }

    /// `codec_args` with every quality number higher by `coarser`.
    fn coarser_codec_args(&self, coarser: i32) -> Vec<String> {
        let mut args = self.codec_args();
        for at in 1..args.len() {
            let quality = matches!(
                args[at - 1].as_str(),
                "-crf" | "-cq" | "-global_quality" | "-qp" | "-qp_i" | "-qp_p" | "-qp_b"
            );
            if let Some(value) = args[at].parse::<i32>().ok().filter(|_| quality) {
                args[at] = (value + coarser).to_string();
            }
        }
        args
    }

    pub fn on_card(&self) -> bool {
        *self != Self::Processor
    }

    /// Where the video is encoded, for the log.
    pub fn describe(&self) -> &'static str {
        match self {
            Self::Processor => "the processor (libx264)",
            Self::Nvenc => "the graphics card (NVIDIA NVENC)",
            Self::Qsv => "the graphics card (Intel Quick Sync)",
            Self::Amf => "the graphics card (AMD AMF)",
            Self::Vaapi(_) => "the graphics card (VA-API)",
        }
    }

    /// `video_chain` with the card's upload at its end, if it needs one.
    pub fn finish_chain(&self, video_chain: &str) -> String {
        match self.upload() {
            Some(upload) if video_chain.is_empty() => upload.to_owned(),
            Some(upload) => format!("{video_chain},{upload}"),
            None => video_chain.to_owned(),
        }
    }

    /// A filter graph whose video comes out at `[v]`, with the card's upload
    /// added: the label to map.
    pub fn finish_graph(&self, graph: &mut String) -> &'static str {
        match self.upload() {
            Some(upload) => {
                graph.push_str(&format!(";[v]{upload}[vcard]"));
                "[vcard]"
            }
            None => "[v]",
        }
    }
}

/// The one `CLIPTERA_ENCODER` (`processor`, `nvenc`, `qsv`, `amf`,
/// `vaapi:/dev/dri/renderD128`) names, for testing: what it fails isn't
/// made again on the processor.
fn chosen() -> Option<VideoEncoder> {
    named(&std::env::var("CLIPTERA_ENCODER").ok()?)
}

/// The encoder for an export with `ffmpeg`: the card's where one works and
/// the setting allows it.
async fn for_export(ffmpeg: &Path) -> VideoEncoder {
    if !encoding::card_allowed() {
        return VideoEncoder::Processor;
    }
    if let Some((tested, found)) = lock().as_ref() {
        if tested == ffmpeg {
            return found.clone();
        }
    }
    let mut found = VideoEncoder::Processor;
    for candidate in candidates() {
        if works(ffmpeg, &candidate).await {
            found = candidate;
            break;
        }
    }
    tracing::info!("Videos are encoded on {}", found.describe());
    *lock() = Some((ffmpeg.to_path_buf(), found.clone()));
    found
}

/// The encoders an export tries: the card's, then the processor's if the
/// card fails. A video made of parts is made again whole: parts from two
/// encoders don't join well. Cancelling drops the export, so a cancelled one
/// is never made again.
///
/// ```ignore
/// let mut tries = Tries::start(ffmpeg).await;
/// let made = loop {
///     let made = make(tries.encoder()).await;
///     if !tries.again(&made) {
///         break made;
///     }
/// };
/// ```
pub struct Tries {
    ffmpeg: PathBuf,
    encoder: VideoEncoder,
    card_failed: bool,
    /// The processor makes again what the card failed.
    fall_back: bool,
}

impl Tries {
    pub async fn start(ffmpeg: &Path) -> Self {
        let chosen = chosen();
        Self {
            ffmpeg: ffmpeg.to_path_buf(),
            fall_back: chosen.is_none(),
            encoder: match chosen {
                Some(encoder) => encoder,
                None => for_export(ffmpeg).await,
            },
            card_failed: false,
        }
    }

    pub fn encoder(&self) -> &VideoEncoder {
        &self.encoder
    }

    /// Whether the processor makes what the card fails.
    pub fn falls_back(&self) -> bool {
        self.fall_back
    }

    /// Whether to make the export again, after a try that ended with `made`;
    /// `encoder` is then the processor's.
    pub fn again<T>(&mut self, made: &Result<T, String>) -> bool {
        match made {
            Err(error) if self.fall_back && self.encoder.on_card() => {
                tracing::warn!(
                    "Encoding on {} failed, so the processor encodes: {error}",
                    self.encoder.describe()
                );
                self.encoder = VideoEncoder::Processor;
                self.card_failed = true;
                true
            }
            // Where the processor fails too, the card wasn't to blame.
            Ok(_) if self.card_failed => {
                tracing::warn!(
                    "The graphics card is not used for encoding until Cliptera starts again"
                );
                *lock() = Some((self.ffmpeg.clone(), VideoEncoder::Processor));
                false
            }
            _ => false,
        }
    }
}

fn lock() -> std::sync::MutexGuard<'static, Option<(PathBuf, VideoEncoder)>> {
    FOUND
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn named(name: &str) -> Option<VideoEncoder> {
    Some(match name {
        "processor" | "cpu" | "libx264" => VideoEncoder::Processor,
        "nvenc" => VideoEncoder::Nvenc,
        "qsv" => VideoEncoder::Qsv,
        "amf" => VideoEncoder::Amf,
        _ => VideoEncoder::Vaapi(PathBuf::from(name.strip_prefix("vaapi:")?)),
    })
}

/// The card encoders to try, best first.
fn candidates() -> Vec<VideoEncoder> {
    if cfg!(windows) {
        return vec![VideoEncoder::Nvenc, VideoEncoder::Qsv, VideoEncoder::Amf];
    }
    let mut nodes: Vec<PathBuf> = std::fs::read_dir("/dev/dri")
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("renderD"))
                })
                .collect()
        })
        .unwrap_or_default();
    nodes.sort();
    std::iter::once(VideoEncoder::Nvenc)
        .chain(nodes.into_iter().map(VideoEncoder::Vaapi))
        .collect()
}

/// Encodes a second of test picture to nowhere.
async fn works(ffmpeg: &Path, encoder: &VideoEncoder) -> bool {
    let mut spec = ProcessSpec::new(ffmpeg)
        .args(["-hide_banner", "-nostdin", "-loglevel", "error"])
        .args(encoder.global_args())
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1280x720:rate=30",
            "-t",
            "1",
        ]);
    if let Some(upload) = encoder.upload() {
        spec = spec.args(["-vf", upload]);
    }
    let spec = spec.args(encoder.codec_args()).args(["-f", "null", "-"]);
    let mut command = Command::from(spec.to_command());
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    matches!(
        tokio::time::timeout(TEST_LIMIT, command.status()).await,
        Ok(Ok(status)) if status.success()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processor_encodes_as_before() {
        let args = VideoEncoder::Processor.codec_args();
        assert_eq!(
            args,
            ["-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p"]
        );
        assert!(VideoEncoder::Processor.global_args().is_empty());
        assert!(!VideoEncoder::Processor.on_card());
    }

    #[test]
    fn only_vaapi_needs_the_frames_on_the_card() {
        let vaapi = VideoEncoder::Vaapi(PathBuf::from("/dev/dri/renderD128"));
        assert_eq!(
            vaapi.global_args(),
            ["-vaapi_device", "/dev/dri/renderD128"]
        );
        assert_eq!(
            vaapi.finish_chain("scale=1080:1920"),
            "scale=1080:1920,format=nv12,hwupload"
        );
        assert_eq!(vaapi.finish_chain(""), "format=nv12,hwupload");
        let mut graph = "[0:v]scale=1080:1920[v]".to_owned();
        assert_eq!(vaapi.finish_graph(&mut graph), "[vcard]");
        assert_eq!(
            graph,
            "[0:v]scale=1080:1920[v];[v]format=nv12,hwupload[vcard]"
        );
        for other in [
            VideoEncoder::Processor,
            VideoEncoder::Nvenc,
            VideoEncoder::Qsv,
            VideoEncoder::Amf,
        ] {
            let mut graph = "[0:v]null[v]".to_owned();
            assert_eq!(other.finish_graph(&mut graph), "[v]");
            assert_eq!(graph, "[0:v]null[v]");
            assert_eq!(other.finish_chain("fps=30"), "fps=30");
        }
    }

    #[test]
    fn every_card_encoder_names_its_codec() {
        for (encoder, codec) in [
            (VideoEncoder::Nvenc, "h264_nvenc"),
            (VideoEncoder::Qsv, "h264_qsv"),
            (VideoEncoder::Amf, "h264_amf"),
            (
                VideoEncoder::Vaapi(PathBuf::from("/dev/dri/renderD129")),
                "h264_vaapi",
            ),
        ] {
            let args = encoder.codec_args();
            assert_eq!(args[..2], ["-c:v", codec]);
            assert!(encoder.on_card());
            // The frame rate is never set here: `output::keep_rate` keeps it.
            assert!(!args.iter().any(|a| a == "-r" || a == "-fps_mode"));
        }
    }

    fn tries(encoder: VideoEncoder) -> Tries {
        Tries {
            ffmpeg: PathBuf::from("/nowhere/ffmpeg"),
            encoder,
            card_failed: false,
            fall_back: true,
        }
    }

    #[test]
    fn what_the_card_fails_the_processor_makes_again() {
        let mut tries = tries(VideoEncoder::Nvenc);
        assert!(tries.again::<()>(&Err("No capable devices found".into())));
        assert_eq!(tries.encoder(), &VideoEncoder::Processor);
        assert!(!tries.again(&Ok(())));
        // Where the processor fails too, there is no third try.
        let mut tries = self::tries(VideoEncoder::Vaapi(PathBuf::from("/dev/dri/renderD128")));
        assert!(tries.again::<()>(&Err("Media tool failed".into())));
        assert!(!tries.again::<()>(&Err("Media tool failed".into())));
        assert!(!tries.card_failed || tries.encoder() == &VideoEncoder::Processor);
    }

    #[test]
    fn a_card_chosen_for_testing_shows_its_failures() {
        let mut tries = Tries {
            fall_back: false,
            ..tries(VideoEncoder::Nvenc)
        };
        assert!(!tries.again::<()>(&Err("No capable devices found".into())));
        assert_eq!(tries.encoder(), &VideoEncoder::Nvenc);
    }

    #[test]
    fn the_processor_and_a_card_that_works_make_it_once() {
        let mut tries = tries(VideoEncoder::Processor);
        assert!(!tries.again::<()>(&Err("No space left on device".into())));
        let mut tries = self::tries(VideoEncoder::Nvenc);
        assert!(!tries.again(&Ok(())));
        assert_eq!(tries.encoder(), &VideoEncoder::Nvenc);
    }

    #[test]
    fn names_choose_an_encoder_for_testing() {
        assert_eq!(named("cpu"), Some(VideoEncoder::Processor));
        assert_eq!(named("nvenc"), Some(VideoEncoder::Nvenc));
        assert_eq!(
            named("vaapi:/dev/dri/renderD128"),
            Some(VideoEncoder::Vaapi(PathBuf::from("/dev/dri/renderD128")))
        );
        assert_eq!(named("something"), None);
    }
}
