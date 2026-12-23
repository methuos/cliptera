//! Takes the background away behind the streamer in a webcam, a person or a
//! character. One model sees the shapes of things and one sees people; from
//! both the streamer is found at a few moments of a clip, and a third model
//! follows them from picture to picture. ONNX Runtime runs them on the
//! processor. All are downloaded when the user first asks for it.

mod models;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::auto_edit::StopWhenDropped;
use super::managed_tools::{self, BigFile};
use super::onnx_runtime;
use super::process::ProcessSpec;
use super::speech::Setup;
use crate::domain::cutout::{
    choose, edge, every, following_size, resized, someone, tidy, working_size, Grey, Moment,
    Motion, FITS, FITS_WELL, PLAYED_AT, SAVED_AT,
};
use crate::domain::media::Rational;
use crate::domain::studio::{steady, Masks};
use crate::domain::{StudioCrop, StudioLayout};
use crate::services::background::BoxFuture;
use crate::services::cutout::{CutoutBackend, CutoutReporter, Picture, Still};
use crate::services::operation::OperationControl;
use models::{Followed, Follower, People, Shapes, SHAPES_SIDE, THREADS};

const PEOPLE: &str = "rvm_mobilenetv3_fp32.onnx";
const SEE: &str = "vision_encoder.onnx";
const OUTLINE: &str = "prompt_encoder_mask_decoder_quantized.onnx";
const LIST: &str = "manifest.json";
const WEIGHTS: &str = "weights.bin";

macro_rules! edgetam {
    ($file:literal) => {
        concat!(
            "https://huggingface.co/onnx-community/EdgeTAM-ONNX/resolve/",
            "9c77c7bff7fd0f3079585fa17af7f730ddc531ed/onnx/",
            $file
        )
    };
}

macro_rules! cutie {
    ($file:literal) => {
        concat!(
            "https://huggingface.co/hkchengrex/Cutie-onnx/resolve/",
            "17415ff162bc734ac6e24d09b6923a1efde03ee1/",
            $file
        )
    };
}

/// The models: Robust Video Matting (GPL-3.0), which knows people; EdgeTAM
/// (Apache-2.0), which knows the shape of anything; and Cutie (MIT), which
/// follows what it was shown. Each as its file is called and where it is.
const MODELS: [(&str, BigFile); 12] = [
    (PEOPLE, BigFile {
        url: "https://github.com/PeterL1n/RobustVideoMatting/releases/download/v1.0.0/rvm_mobilenetv3_fp32.onnx",
        sha256: "88d4531297118f595bf2fd60f6f566aec2e559393802d1f436c380f0cbbd2828",
        size: 14_975_696,
    }),
    (SEE, BigFile {
        url: edgetam!("vision_encoder.onnx"),
        sha256: "ed068218eba96760fe02d04ce899c449660ac813a088d80ed7f42c8bb01e7cec",
        size: 192_225,
    }),
    ("vision_encoder.onnx_data", BigFile {
        url: edgetam!("vision_encoder.onnx_data"),
        sha256: "21e75dba7077dfcb53e8c9a6e99977156f2240ff3f1f9cddc43d66aa1ecb528e",
        size: 19_532_576,
    }),
    (OUTLINE, BigFile {
        url: edgetam!("prompt_encoder_mask_decoder_quantized.onnx"),
        sha256: "cc686b26a2b9ef32387a2b8dabd2f8425b4e948af2e117965cf676ad64854041",
        size: 290_415,
    }),
    ("prompt_encoder_mask_decoder_quantized.onnx_data", BigFile {
        url: edgetam!("prompt_encoder_mask_decoder_quantized.onnx_data"),
        sha256: "f10132c5f6fbdf2c4f7e9f0148ce8fde4b7d8887f6f512f58fe0b693a89d985f",
        size: 8_662_016,
    }),
    (LIST, BigFile {
        url: cutie!("manifest.json"),
        sha256: "05588cbece14de93154424c9a8a8c288e3aed101ebdb50409e06977dab45ee88",
        size: 46_682,
    }),
    (WEIGHTS, BigFile {
        url: cutie!("weights.bin"),
        sha256: "77c6696f716fab32a64c19702a9ec7e07f89a2c3159fda0d90a10f52c6226331",
        size: 29_007_422,
    }),
    ("image_encoder.onnx", BigFile {
        url: cutie!("image_encoder.onnx"),
        sha256: "89ce07fcbb5cfc12638763e80303d4e67fadac13bfae48c07031a232ab0a0e25",
        size: 12_275,
    }),
    ("mask_encoder.onnx", BigFile {
        url: cutie!("mask_encoder.onnx"),
        sha256: "9f947afa2a71e77c1eefc6ed330a472e17602b11b8e1f2e843216c16ed8a4bd3",
        size: 36_490,
    }),
    ("pixel_readout.onnx", BigFile {
        url: cutie!("pixel_readout.onnx"),
        sha256: "794a8e012265654c6dcb03535597f45b9007e4f0816fccf55d573ae0c1dbebdb",
        size: 8_421,
    }),
    ("object_transformer.onnx", BigFile {
        url: cutie!("object_transformer.onnx"),
        sha256: "a5071f450079473ee906b6e7807d434072a407456957a650b78ddecf2184958e",
        size: 91_389,
    }),
    ("decoder.onnx", BigFile {
        url: cutie!("decoder.onnx"),
        sha256: "ac18c952b099dc4d5f47f7ff6de09f6d30b542136399a487786764d41f918cc8",
        size: 14_121,
    }),
];
const BUSY: &str = "Background removal is already being set up in another Cliptera window";
/// Nobody is in a webcam that shows someone in fewer of its frames.
const SEEN_IN: f32 = 0.05;
/// At how many moments of a clip the streamer is looked for, to find one that
/// shows them well,
const MOMENTS: u32 = 3;
/// and in how many pictures of a video that plays.
const PICTURES: usize = 3;
/// What is seen round a webcam, as a share of its longer side: it tells what
/// goes on behind it from what is in it.
const AROUND: f32 = 0.11;
/// Who isn't seen in so many pictures is looked for again.
const GONE: u32 = 3;

struct Files {
    library: PathBuf,
    home: PathBuf,
}

fn files_in(home: &Path) -> Option<Files> {
    let there = MODELS.iter().all(|(name, _)| home.join(name).is_file());
    there.then_some(Files {
        library: onnx_runtime::library_in(home)?,
        home: home.to_owned(),
    })
}

fn locate() -> Option<Files> {
    files_in(&onnx_runtime::home()?)
}

/// Blocking. What was downloaded stays when it is stopped.
fn install(setup: &Setup) -> Result<(), String> {
    let home = onnx_runtime::home().ok_or("Cannot locate the per-user data folder")?;
    let _lock = onnx_runtime::lock(&home, setup, BUSY)?;
    let step = setup.step("Downloading background removal (100 MB)");
    let models: f64 = MODELS.iter().map(|(_, file)| file.size as f64).sum();
    let whole = onnx_runtime::DOWNLOAD + models;
    onnx_runtime::install(&home, &|bytes| step.show(bytes / whole))?;
    let mut done = onnx_runtime::DOWNLOAD;
    for (name, file) in &MODELS {
        managed_tools::download_big(file, &home.join(name), &|share| {
            step.show(((done + share * file.size as f64) / whole).min(0.99))
        })?;
        done += file.size as f64;
    }
    let files = files_in(&home).ok_or("Background removal is missing after the installation")?;
    if !setup.goes_on() {
        return Err(managed_tools::STOPPED.into());
    }
    // That all of it runs here.
    Finder::open(&files)?;
    let (size, rgb) = ((128, 128), vec![0; 128 * 128 * 3]);
    let mut follower = Follower::open(&files, THREADS)?;
    let mut one = follower.follow(&rgb, size, &[true; 128 * 128])?;
    follower.find(&mut one, &rgb).map(|_| ())
}

/// Finds the streamer in a webcam at one moment.
struct Finder {
    people: People,
    shapes: Shapes,
}

/// A picture of a webcam, and what is the streamer in it.
type Shown = (Vec<u8>, Vec<bool>);

/// What a webcam shows at a moment, and its picture as it is followed.
type Look = (Moment, Vec<u8>);

impl Finder {
    fn open(files: &Files) -> Result<Self, String> {
        Ok(Self {
            people: People::open(files)?,
            shapes: Shapes::open(files)?,
        })
    }

    /// `size`: the webcam's, as it is followed.
    fn look(
        &mut self,
        picture: &Picture,
        crop: StudioCrop,
        size: (u32, u32),
    ) -> Result<Look, String> {
        let (wide, webcam) = around(crop, (picture.width, picture.height));
        let side = (SHAPES_SIDE, SHAPES_SIDE);
        let shape = self
            .shapes
            .streamer(&cut(picture, wide, side), webcam, size)?;
        let (_, _, width, height) = crop.pixels(picture.width, picture.height);
        let larger = working_size(width, height);
        let mut person = self.people.find(&cut(picture, crop, larger), larger)?;
        let width = larger.0 as usize;
        tidy(&mut person, width);
        let area = (0, 0, width, larger.1 as usize);
        let person = resized(&person, width, area, (size.0 as usize, size.1 as usize));
        Ok((Moment { shape, person }, cut(picture, crop, size)))
    }
}

/// Who is followed in a webcam: the picture that shows them best, and what is
/// them in it.
fn best(looks: &[Look], size: (u32, u32)) -> Option<(usize, Vec<bool>)> {
    let width = size.0 as usize;
    let moments: Vec<&Moment> = looks.iter().map(|(moment, _)| moment).collect();
    choose(&moments, width)
}

/// A little more of a picture of this size than `crop`, and where `crop` is
/// in it, as shares of it: left, top, right and bottom.
fn around(crop: StudioCrop, (width, height): (u32, u32)) -> (StudioCrop, [f32; 4]) {
    let (w, h) = (width as f32, height as f32);
    let more = (crop.width * w).max(crop.height * h) * AROUND;
    let (left, top) = ((crop.x - more / w).max(0.0), (crop.y - more / h).max(0.0));
    let right = (crop.x + crop.width + more / w).min(1.0);
    let bottom = (crop.y + crop.height + more / h).min(1.0);
    let wide = StudioCrop::new(left, top, right - left, bottom - top);
    let (x, y, w, h) = wide.pixels(width, height);
    let (cx, cy, cw, ch) = crop.pixels(width, height);
    let across = |at: u32| at.saturating_sub(x) as f32 / w.max(1) as f32;
    let down = |at: u32| at.saturating_sub(y) as f32 / h.max(1) as f32;
    (wide, [across(cx), down(cy), across(cx + cw), down(cy + ch)])
}

/// Runs `work` on a thread that gives way to everything else the computer
/// does, such as a video that plays.
pub(super) async fn gently<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (done, result) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("cutout".into())
        .spawn(move || {
            // On Linux it is the thread's own, and that of those it starts.
            #[cfg(target_os = "linux")]
            // SAFETY: changes nothing but this thread's priority.
            unsafe {
                libc::nice(10);
            }
            #[cfg(windows)]
            // SAFETY: as above.
            unsafe {
                use windows_sys::Win32::System::Threading::{
                    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
                };
                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            let _ = done.send(work());
        })
        .map_err(|e| e.to_string())?;
    result
        .await
        .unwrap_or_else(|_| Err("the work stopped unexpectedly".into()))
}

/// The part of a video a clip is made from.
pub struct Footage<'a> {
    pub ffmpeg: &'a Path,
    pub input: &'a Path,
    /// Where it starts and how long it is, in seconds, unless it is the whole
    /// file. Given to FFmpeg as when the clip is made.
    pub part: Option<(f64, f64)>,
    pub length: Option<f64>,
    pub resolution: Option<(u32, u32)>,
    pub rate: Rational,
}

/// What the streamer is cut out of: a part of a video's pictures, as FFmpeg
/// makes them.
pub struct Scene<'a> {
    pub ffmpeg: &'a Path,
    pub input: &'a Path,
    /// What of the file is read: where it starts and how long it is.
    pub part: Option<(f64, f64)>,
    /// Filters that make the frames a mask is wanted for.
    pub pictures: String,
    /// Filters that make a whole picture of `resolution` at any moment.
    pub picture: String,
    pub resolution: (u32, u32),
    /// The moments of the file the streamer is looked for at.
    pub moments: Vec<f64>,
    pub rate: Rational,
    pub frames: Option<f64>,
    pub crop: StudioCrop,
}

/// Where the streamer is in `scene`, as a video: white on black, a frame for
/// each of its own. Whether there was anyone. `tell` hears how much is done.
pub async fn mask(
    scene: &Scene<'_>,
    mask: &Path,
    tell: impl Fn(Option<f32>) + Send + 'static,
) -> Result<bool, String> {
    let files = locate()
        .ok_or("Background removal isn't set up. Switch it off and on again on the webcam.")?;
    let (_, _, width, height) = scene.crop.pixels(scene.resolution.0, scene.resolution.1);
    let drawn = working_size(width, height);
    let size = following_size(width, height, SAVED_AT);
    let stop = StopWhenDropped::default();
    let job = MaskJob {
        files,
        crop: scene.crop,
        resolution: scene.resolution,
        moments: moments(scene),
        every: every(scene.rate.as_f64()),
        read: reading(scene, size),
        write: writing(scene, mask, drawn),
        drawn,
        size,
        frames: scene.frames,
        tell: Box::new(tell),
        stop: stop.0.clone(),
    };
    gently(move || job.run()).await
}

/// Where the people are in the webcams shown without their background, as
/// videos in `folder`, in the order of their inputs after the clip's own.
/// Webcams with nobody in them keep their background, which is told.
pub async fn masks(
    footage: &Footage<'_>,
    layout: &StudioLayout,
    folder: &Path,
    control: &OperationControl,
) -> Result<(Masks, Vec<PathBuf>), String> {
    let wanted: Vec<usize> = (0..layout.cams.len())
        .filter(|i| layout.cams[*i].cut_out)
        .collect();
    let mut masks = Masks {
        rate: footage.rate,
        inputs: vec![None; layout.cams.len()],
    };
    let mut videos = Vec::new();
    for (done, cam) in wanted.iter().enumerate() {
        let (width, height) = footage.resolution.unwrap_or((1920, 1080));
        let (start, length) = footage.part.unwrap_or((0.0, 0.0));
        let length = footage.length.unwrap_or(length);
        let path = folder.join(format!("mask{cam}.mkv"));
        let scene = Scene {
            ffmpeg: footage.ffmpeg,
            input: footage.input,
            part: footage.part,
            pictures: steady(footage.rate),
            picture: format!("scale={width}:{height}"),
            resolution: (width, height),
            moments: spread(start, length),
            rate: footage.rate,
            frames: footage
                .length
                .map(|seconds| (seconds * footage.rate.as_f64()).max(1.0)),
            crop: layout.cams[*cam].crop,
        };
        let (first, all, report) = (done as f32, wanted.len() as f32, control.clone());
        let tell = move |share: Option<f32>| {
            let share = share.map(|share| (first + share) / all);
            report.report("Removing the background", share);
        };
        let someone = mask(&scene, &path, tell).await?;
        if someone {
            videos.push(path);
            masks.inputs[*cam] = Some(videos.len());
        } else {
            tracing::warn!("Nobody was found in webcam {}", cam + 1);
            control.note(format!(
                "Nobody was found in webcam {}, so its background stays",
                cam + 1
            ));
        }
    }
    Ok((masks, videos))
}

/// A few moments from all over a part of a file.
pub fn spread(start: f64, length: f64) -> Vec<f64> {
    let share = |moment: u32| (f64::from(moment) + 0.5) / f64::from(MOMENTS);
    (0..MOMENTS).map(|m| start + length * share(m)).collect()
}

/// Whole pictures at the scene's moments.
fn moments(scene: &Scene) -> Vec<ProcessSpec> {
    let picture = |at: &f64| {
        ProcessSpec::new(scene.ffmpeg)
            .args(["-hide_banner", "-nostdin", "-loglevel", "error"])
            .args(["-ss", &format!("{at:.6}"), "-i"])
            .arg(scene.input)
            .args(["-map", "0:v:0", "-frames:v", "1"])
            .args(["-vf", &scene.picture])
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
    };
    scene.moments.iter().map(picture).collect()
}

fn reading(scene: &Scene, (width, height): (u32, u32)) -> ProcessSpec {
    let mut spec =
        ProcessSpec::new(scene.ffmpeg).args(["-hide_banner", "-nostdin", "-loglevel", "error"]);
    if let Some((start, length)) = scene.part {
        spec = spec.args(["-ss", &format!("{start:.6}"), "-t", &format!("{length:.6}")]);
    }
    let chain = format!(
        "{},{},scale={width}:{height}:flags=bicubic",
        scene.pictures,
        scene.crop.crop_filter()
    );
    spec.arg("-i")
        .arg(scene.input)
        .args(["-map", "0:v:0", "-vf", &chain])
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
}

fn writing(scene: &Scene, mask: &Path, (width, height): (u32, u32)) -> ProcessSpec {
    ProcessSpec::new(scene.ffmpeg)
        .args(["-hide_banner", "-y", "-loglevel", "error"])
        .args(["-f", "rawvideo", "-pix_fmt", "gray"])
        .args(["-video_size", &format!("{width}x{height}")])
        .args(["-framerate", &scene.rate.ratio(), "-i", "-"])
        .args(["-c:v", "ffv1"])
        .arg(mask)
}

/// Never outlives what started it.
pub(super) struct Running(pub(super) Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct MaskJob {
    files: Files,
    crop: StudioCrop,
    resolution: (u32, u32),
    moments: Vec<ProcessSpec>,
    every: u32,
    read: ProcessSpec,
    write: ProcessSpec,
    size: (u32, u32),
    /// How large the masks are drawn.
    drawn: (u32, u32),
    frames: Option<f64>,
    tell: Box<dyn Fn(Option<f32>) + Send>,
    stop: Arc<AtomicBool>,
}

impl MaskJob {
    fn goes_on(&self) -> Result<(), String> {
        match self.stop.load(Ordering::Relaxed) {
            true => Err(managed_tools::STOPPED.into()),
            false => Ok(()),
        }
    }

    /// The streamer, as they are shown to what follows them.
    fn streamer(&self) -> Result<Option<Shown>, String> {
        let mut finder = Finder::open(&self.files)?;
        let (width, height) = self.resolution;
        let mut looks = Vec::new();
        for moment in &self.moments {
            self.goes_on()?;
            let mut reader = start(moment, Stdio::null(), Stdio::piped())?;
            let mut pixels = reader.0.stdout.take().ok_or("FFmpeg has no output")?;
            let mut rgba = vec![0u8; width as usize * height as usize * 4];
            // None where the video ends early.
            if read_whole(&mut pixels, &mut rgba)? {
                let picture = Picture {
                    width,
                    height,
                    rgba: Arc::new(rgba),
                };
                looks.push(finder.look(&picture, self.crop, self.size)?);
            }
        }
        if looks.is_empty() {
            return Err("the webcam's pictures could not be read".into());
        }
        let chosen = best(&looks, self.size);
        Ok(chosen.map(|(moment, shape)| (looks.swap_remove(moment).1, shape)))
    }

    /// Blocking. Whether there was anyone.
    fn run(self) -> Result<bool, String> {
        let Some((shown, shape)) = self.streamer()? else {
            return Ok(false);
        };
        let (width, height) = self.size;
        let mut follower = Follower::open(&self.files, THREADS)?;
        let mut one = follower.follow(&shown, self.size, &shape)?;
        let mut reader = start(&self.read, Stdio::null(), Stdio::piped())?;
        let mut writer = start(&self.write, Stdio::piped(), Stdio::null())?;
        let mut pictures = reader.0.stdout.take().ok_or("FFmpeg has no output")?;
        let mut masks = writer.0.stdin.take().ok_or("FFmpeg has no input")?;
        let mut keep = |mask: &[f32]| {
            let area = (0, 0, width as usize, height as usize);
            let to = (self.drawn.0 as usize, self.drawn.1 as usize);
            let drawn = resized(mask, width as usize, area, to).into_iter();
            let bytes: Vec<u8> = drawn.map(|a| (edge(a) * 255.0).round() as u8).collect();
            masks
                .write_all(&bytes)
                .map_err(|e| format!("the cut-out could not be kept: {e}"))
        };
        let mut picture = vec![0u8; (width * height * 3) as usize];
        let (mut frames, mut looks, mut seen, mut told) = (0u32, 0u32, 0u32, None);
        let mut last: Option<Known> = None;
        // The pictures since the last look.
        let mut passed: Vec<Vec<u8>> = Vec::new();
        while read_whole(&mut pictures, &mut picture)? {
            self.goes_on()?;
            let between = frames % self.every;
            frames += 1;
            if between != 0 {
                passed.push(picture.clone());
                continue;
            }
            let mask = Known::new(
                look(&mut follower, &mut one, &picture)?,
                &picture,
                self.size,
            );
            looks += 1;
            seen += u32::from(someone(&mask.mask));
            if let Some(last) = &last {
                let middle = passed.len() / 2;
                let turned = passed.get(middle).is_some_and(|rgb| {
                    let grey = Grey::of::<3>(rgb, 0, self.size.0 as usize * 3, last.size);
                    [last, &mask]
                        .iter()
                        .all(|one| one.motion(&grey).1 > FITS_WELL)
                });
                if turned {
                    let (before, rest) = passed.split_at(middle);
                    let halfway = look(&mut follower, &mut one, &rest[0])?;
                    let halfway = Known::new(halfway, &rest[0], self.size);
                    on_the_way(last, &halfway, before, &mut keep)?;
                    keep(&halfway.mask)?;
                    on_the_way(&halfway, &mask, &rest[1..], &mut keep)?;
                } else {
                    on_the_way(last, &mask, &passed, &mut keep)?;
                }
            }
            keep(&mask.mask)?;
            passed.clear();
            last = Some(mask);
            let done = self
                .frames
                .map(|all| (f64::from(frames) / all).min(1.0) as f32);
            let percent = done.map(|share| (share * 100.0) as u32);
            if told != Some(percent) {
                told = Some(percent);
                (self.tell)(done);
            }
        }
        if let Some(last) = &last {
            on_the_way(last, last, &passed, &mut keep)?;
        }
        drop(masks);
        let ended = |child: &mut Running| child.0.wait().map_err(|e| e.to_string());
        let (read, written) = (ended(&mut reader)?, ended(&mut writer)?);
        if frames == 0 || !read.success() {
            return Err("the webcam's pictures could not be read".into());
        }
        if !written.success() {
            return Err("the cut-out could not be kept".into());
        }
        Ok(seen as f32 >= looks as f32 * SEEN_IN)
    }
}

/// The streamer in the next picture, without pieces of the game beside them.
fn look(follower: &mut Follower, one: &mut Followed, rgb: &[u8]) -> Result<Vec<f32>, String> {
    let mut mask = follower.find(one, rgb)?;
    tidy(&mut mask, one.width());
    Ok(mask)
}

/// A mask, and what is needed to see how who is in it moved.
struct Known {
    mask: Vec<f32>,
    grey: Grey,
    inside: Vec<bool>,
    size: (usize, usize),
}

impl Known {
    fn new(mask: Vec<f32>, rgb: &[u8], size: (u32, u32)) -> Self {
        let size = (size.0 as usize, size.1 as usize);
        let grey = Grey::of::<3>(rgb, 0, size.0 * 3, size);
        let inside = grey.inside(|x, y| {
            let (x, y) = ((x * size.0 as f32) as usize, (y * size.1 as f32) as usize);
            mask[y * size.0 + x] > 0.8
        });
        Self {
            mask,
            grey,
            inside,
            size,
        }
    }

    /// How they moved to another picture, and how different that still is.
    fn motion(&self, now: &Grey) -> (Motion, f32) {
        Motion::between(&self.grey, now, &self.inside, Motion::default())
    }
}

/// Keeps a mask for each of the pictures between two that are known.
fn on_the_way(
    from: &Known,
    to: &Known,
    pictures: &[Vec<u8>],
    keep: &mut impl FnMut(&[f32]) -> Result<(), String>,
) -> Result<(), String> {
    for (step, rgb) in pictures.iter().enumerate() {
        let share = (step + 1) as f32 / (pictures.len() + 1) as f32;
        let grey = Grey::of::<3>(rgb, 0, from.size.0 * 3, from.size);
        let ((before, before_off), (after, after_off)) = (from.motion(&grey), to.motion(&grey));
        // Who turned round in between is as they were, or as they are: half
        // of each is neither.
        let share = match (before_off > FITS, after_off > FITS) {
            (false, true) => 0.0,
            (true, false) => 1.0,
            (true, true) => f32::from(u8::from(after_off < before_off)),
            (false, false) => share,
        };
        let before = before.moved(&from.mask, from.size.0);
        let after = after.moved(&to.mask, to.size.0);
        let pairs = before.iter().zip(&after);
        let mixed: Vec<f32> = pairs.map(|(a, b)| a + (b - a) * share).collect();
        keep(&mixed)?;
    }
    Ok(())
}

pub(super) fn start(spec: &ProcessSpec, stdin: Stdio, stdout: Stdio) -> Result<Running, String> {
    spec.to_command()
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::null())
        .spawn()
        .map(Running)
        .map_err(|e| format!("could not start FFmpeg: {e}"))
}

/// Fills `buffer`, or answers `false` at the end.
pub(super) fn read_whole(from: &mut impl Read, buffer: &mut [u8]) -> Result<bool, String> {
    match from.read_exact(buffer) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

/// [`CutoutBackend`] with the real models.
#[derive(Default)]
pub struct Cutout {
    /// Kept between the stills of a preview.
    preview: Arc<Mutex<Preview>>,
}

#[derive(Default)]
struct Preview {
    /// Only while someone is looked for.
    finder: Option<Finder>,
    follower: Option<Follower>,
    webcams: Vec<Webcam>,
}

/// A webcam of the preview, and who was found in it.
struct Webcam {
    crop: StudioCrop,
    size: (u32, u32),
    looks: Vec<Look>,
    /// And the look they were shown in.
    one: Option<(usize, Followed)>,
    /// In how many pictures they weren't seen.
    gone: u32,
}

impl Preview {
    fn stills(&mut self, picture: &Picture, crops: &[StudioCrop]) -> Result<Vec<Still>, String> {
        let mut kept = std::mem::take(&mut self.webcams);
        let mut stills = Vec::new();
        for crop in crops {
            let (_, _, width, height) = crop.pixels(picture.width, picture.height);
            let size = following_size(width, height, PLAYED_AT);
            let known = kept
                .iter()
                .position(|webcam| webcam.crop == *crop && webcam.size == size);
            let mut webcam = known.map_or_else(
                || Webcam {
                    crop: *crop,
                    size,
                    looks: Vec::new(),
                    one: None,
                    gone: 0,
                },
                |at| kept.swap_remove(at),
            );
            let person = match width * height {
                0 => None,
                _ => self.person(&mut webcam, picture)?,
            };
            self.webcams.push(webcam);
            stills.push(Still {
                crop: *crop,
                person,
            });
        }
        if self.webcams.iter().all(|cam| cam.looks.len() >= PICTURES) {
            self.finder = None;
        }
        Ok(stills)
    }

    fn person(
        &mut self,
        webcam: &mut Webcam,
        picture: &Picture,
    ) -> Result<Option<Picture>, String> {
        let files = || locate().ok_or("Background removal isn't set up");
        if self.follower.is_none() {
            self.follower = Some(Follower::open(&files()?, 1)?);
        }
        let follower = self.follower.as_mut().ok_or("there is no follower")?;
        if webcam.gone >= GONE {
            webcam.looks.clear();
            (webcam.one, webcam.gone) = (None, 0);
        }
        // The first pictures may not show them well.
        if webcam.looks.len() < PICTURES {
            if self.finder.is_none() {
                self.finder = Some(Finder::open(&files()?)?);
            }
            let finder = self.finder.as_mut().ok_or("there is no finder")?;
            let look = finder.look(picture, webcam.crop, webcam.size)?;
            webcam.looks.push(look);
            let shown = webcam.one.as_ref().map(|(look, _)| *look);
            match best(&webcam.looks, webcam.size) {
                Some((look, shape)) if shown != Some(look) => {
                    let one = follower.follow(&webcam.looks[look].1, webcam.size, &shape)?;
                    webcam.one = Some((look, one));
                }
                Some(_) => {}
                None => webcam.one = None,
            }
        }
        let Some((_, one)) = &mut webcam.one else {
            webcam.gone += 1;
            return Ok(None);
        };
        let mask = look(follower, one, &cut(picture, webcam.crop, webcam.size))?;
        if !someone(&mask) {
            webcam.gone += 1;
            return Ok(None);
        }
        webcam.gone = 0;
        let (_, _, width, height) = webcam.crop.pixels(picture.width, picture.height);
        let (width, height) = working_size(width, height);
        let rgb = cut(picture, webcam.crop, (width, height));
        let (w, h) = (webcam.size.0 as usize, webcam.size.1 as usize);
        let mask = resized(&mask, w, (0, 0, w, h), (width as usize, height as usize));
        let mut rgba = Vec::with_capacity(mask.len() * 4);
        for (pixel, alpha) in rgb.as_chunks::<3>().0.iter().zip(&mask) {
            rgba.extend_from_slice(pixel);
            rgba.push((alpha * 255.0).round() as u8);
        }
        Ok(Some(Picture {
            width,
            height,
            rgba: Arc::new(rgba),
        }))
    }
}

impl CutoutBackend for Cutout {
    fn ready(&self) -> bool {
        locate().is_some()
    }

    fn set_up(&self, report: CutoutReporter) -> BoxFuture<Result<(), String>> {
        Box::pin(async move {
            let stop = StopWhenDropped::default();
            let stopped = stop.0.clone();
            tokio::task::spawn_blocking(move || {
                install(&Setup {
                    progress: &|text, share| report.progress(text, share),
                    stop: &stopped,
                })
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
        })
    }

    fn stills(
        &self,
        picture: Picture,
        crops: Vec<StudioCrop>,
    ) -> BoxFuture<Result<Vec<Still>, String>> {
        let preview = self.preview.clone();
        Box::pin(async move {
            gently(move || {
                let mut preview = preview.lock().unwrap_or_else(|p| p.into_inner());
                let stills = preview.stills(&picture, &crops);
                if stills.is_err() {
                    *preview = Preview::default();
                }
                stills
            })
            .await
        })
    }

    fn rest(&self) {
        // One that is being used goes the next time.
        if let Ok(mut preview) = self.preview.try_lock() {
            *preview = Preview::default();
        }
    }
}

/// `crop` of `picture`, `width` by `height`, without its opacity.
fn cut(picture: &Picture, crop: StudioCrop, (width, height): (u32, u32)) -> Vec<u8> {
    let (left, top, w, h) = crop.pixels(picture.width, picture.height);
    let row = picture.width as usize * 4;
    let mut rgb = Vec::with_capacity((width * height * 3) as usize);
    if width > w && height > h && w > 0 && h > 0 {
        let planes = [0, 1, 2].map(|plane| {
            let pixels = (0..h as usize).flat_map(|y| {
                let start = (top as usize + y) * row + left as usize * 4 + plane;
                let line = picture.rgba.get(start..).unwrap_or_default();
                line.iter().step_by(4).take(w as usize)
            });
            let mut plane: Vec<f32> = pixels.map(|value| f32::from(*value)).collect();
            plane.resize((w * h) as usize, 0.0);
            let area = (0, 0, w as usize, h as usize);
            resized(&plane, w as usize, area, (width as usize, height as usize))
        });
        for ((r, g), b) in planes[0].iter().zip(&planes[1]).zip(&planes[2]) {
            rgb.extend([r, g, b].map(|value| value.round() as u8));
        }
        return rgb;
    }
    // The average of the pixels each one stands for.
    let span = |at: u32, size: u32, of: u32| {
        let from = at * of / size;
        from..((at + 1) * of / size).max(from + 1).min(of)
    };
    for y in 0..height {
        let rows = span(y, height, h);
        for x in 0..width {
            let mut sum = [0u32; 3];
            let mut count = 0;
            for sy in rows.clone() {
                for sx in span(x, width, w) {
                    let at = (top + sy) as usize * row + (left + sx) as usize * 4;
                    if let Some(pixel) = picture.rgba.get(at..at + 3) {
                        for (sum, value) in sum.iter_mut().zip(pixel) {
                            *sum += u32::from(*value);
                        }
                        count += 1;
                    }
                }
            }
            rgb.extend(sum.map(|sum| (sum / count.max(1)) as u8));
        }
    }
    rgb
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_webcam_is_cut_from_the_picture_at_its_working_size() {
        // Red on the left, blue on the right.
        let (width, height) = (200u32, 100u32);
        let mut rgba = Vec::new();
        for _ in 0..height {
            for x in 0..width {
                let colour = if x < 100 {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 255]
                };
                rgba.extend(colour);
            }
        }
        let picture = Picture {
            width,
            height,
            rgba: Arc::new(rgba),
        };
        let crop = StudioCrop::new(0.25, 0.0, 0.5, 1.0);
        for size in [(100, 100), (50, 50), (40, 60), (300, 200)] {
            let rgb = cut(&picture, crop, size);
            assert_eq!(rgb.len(), (size.0 * size.1 * 3) as usize);
            assert_eq!(&rgb[..3], [255, 0, 0]);
            let last = (size.0 as usize - 1) * 3;
            assert_eq!(&rgb[last..last + 3], [0, 0, 255]);
        }
    }

    #[test]
    fn it_is_ready_once_all_its_parts_are_there() {
        let dir = tempfile::tempdir().unwrap();
        let library = match cfg!(windows) {
            true => dir.path().join("env/Library/bin/onnxruntime.dll"),
            false => dir.path().join("env/lib/libonnxruntime.so"),
        };
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        for part in MODELS.iter().map(|(name, _)| dir.path().join(name)) {
            assert!(files_in(dir.path()).is_none());
            std::fs::write(part, b"").unwrap();
        }
        assert!(files_in(dir.path()).is_none());
        std::fs::write(&library, b"").unwrap();
        assert!(files_in(dir.path()).is_some());
    }

    #[test]
    fn masks_go_from_one_to_the_next() {
        let size = (48, 48);
        let grey = |level: u8| vec![level; 48 * 48 * 3];
        let known = |alpha, level| Known::new(vec![alpha; 48 * 48], &grey(level), size);
        let between = |from: &Known, to: &Known, pictures: &[Vec<u8>]| {
            let mut kept = Vec::new();
            let mut keep = |mask: &[f32]| {
                kept.push((mask[0] * 100.0).round() as u32);
                Ok(())
            };
            on_the_way(from, to, pictures, &mut keep).unwrap();
            kept
        };
        let (from, to) = (known(0.84, 90), known(1.0, 90));
        assert_eq!(between(&from, &to, &vec![grey(90); 3]), [88, 92, 96]);
        assert!(between(&from, &to, &[]).is_empty());
        // Who turned round is one or the other, never half of each.
        let turned = known(1.0, 200);
        let pictures = [grey(90), grey(90), grey(200)];
        assert_eq!(between(&from, &turned, &pictures), [84, 84, 100]);
        // And who came in is as they are then.
        assert_eq!(between(&known(0.0, 90), &to, &[grey(90)]), [100]);
    }

    #[test]
    fn what_is_round_a_webcam_is_seen_too() {
        let crop = StudioCrop::new(0.5, 0.5, 0.2, 0.2);
        let (wide, at) = around(crop, (1000, 1000));
        assert_eq!(wide.pixels(1000, 1000), (478, 478, 244, 244));
        assert!((at[0] - 22.0 / 244.0).abs() < 1e-3 && (at[2] - 222.0 / 244.0).abs() < 1e-3);
        // Nothing is beyond the picture.
        let (_, at) = around(StudioCrop::new(0.0, 0.8, 0.2, 0.2), (1000, 1000));
        assert_eq!((at[0], at[3]), (0.0, 1.0));
    }
}
