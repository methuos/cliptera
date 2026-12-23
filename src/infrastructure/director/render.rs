//! Makes the directed video. Every shot is made by itself, with an exact
//! number of pictures, so that nothing can drift; the sound is taken from the
//! master in one piece and put under all of them at the end.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::process::Command;

use crate::domain::director::crop::{Key, Pane};
use crate::domain::director::{Area, Camera, Composed, DirectorSettings, Project, Quality, Shot};
use crate::domain::media::Rational;
use crate::infrastructure::auto_edit::{execute, rendered_seconds};
use crate::infrastructure::encoder::{Tries, VideoEncoder};
use crate::infrastructure::output::{self, OutputWorkspace};
use crate::infrastructure::process::ProcessSpec;
use crate::services::director::{DirectorReporter, DirectorUpdate, RenderRequest};

const PATIENCE: Duration = Duration::from_secs(24 * 60 * 60);
const SCALER: &str = "flags=bicubic+accurate_rnd";

/// A shot, or the part of it that is made.
struct Piece<'a> {
    camera: &'a Camera,
    composed: Composed,
    /// The project's time when it starts.
    start: f64,
    /// What of the camera's file may be shown, in its own time.
    span: (f64, f64),
    frames: u64,
}

/// The pieces between two times of the project.
fn pieces<'a>(
    project: &'a Project,
    settings: &DirectorSettings,
    rate: Rational,
) -> Result<Vec<Piece<'a>>, String> {
    let (from, to) = project.span();
    let fps = rate.as_f64();
    let frame = |at: f64| ((at.clamp(from, to) - from) * fps).round() as u64;
    let mut pieces = Vec::new();
    for shot in &project.shots {
        let (first, last) = (frame(shot.start), frame(shot.end));
        if last <= first {
            continue;
        }
        let camera = project
            .cameras
            .get(shot.camera)
            .ok_or("A shot's camera is not in the project")?;
        let composed = project
            .composed(shot, settings)
            .ok_or("Analyse the video first")?;
        pieces.push(piece(shot, camera, composed, (from, first, last), fps));
    }
    match pieces.is_empty() {
        true => Err("There is nothing to make a video from".into()),
        false => Ok(pieces),
    }
}

fn piece<'a>(
    shot: &Shot,
    camera: &'a Camera,
    composed: Composed,
    (from, first, last): (f64, u64, u64),
    fps: f64,
) -> Piece<'a> {
    // A quarter of a picture early, so that rounding can't leave out the
    // first one of a shot nor take in the first of the next.
    let early = 0.25 / camera.rate.as_f64();
    let start = from + first as f64 / fps;
    let own = |at: f64| camera.clock.camera(at) - early;
    Piece {
        camera,
        composed,
        start,
        span: (own(shot.start.max(from)).max(0.0), own(shot.end)),
        frames: last - first,
    }
}

fn even(value: f64) -> i64 {
    (value / 2.0).round() as i64 * 2
}

/// The sum of a value's first place and of all its moves, for FFmpeg to work
/// out at every picture. `t0`: the time of the first one.
fn moving(keys: &[Key], t0: f64, value: &dyn Fn(&Area) -> f64) -> String {
    let mut text = String::new();
    let mut last = 0.0;
    for (number, key) in keys.iter().enumerate() {
        let next = value(&key.area);
        let (at, by) = (key.at - t0, next - last);
        last = next;
        if number == 0 {
            text = format!("{next:.4}");
        } else if by.abs() < 1e-4 {
            continue;
        } else if key.glide <= 0.0 {
            text.push_str(&format!("{by:+.4}*gte(t,{at:.4})"));
        } else {
            // Slow at both ends, as `eased`.
            text.push_str(&format!(
                "{by:+.4}*(st(0,clip((t-({at:.4}))/{:.4},0,1))*0+ld(0)*ld(0)*(3-2*ld(0)))",
                key.glide
            ));
        }
    }
    text
}

/// Cuts one pane out of the camera's picture: from `input` to `output`.
fn pane_filter(
    pane: &Pane,
    (wide, high): (u32, u32),
    (width, height): (i64, i64),
    t0: f64,
    fps: &str,
    (input, output): (&str, &str),
) -> String {
    let (wide, high) = (f64::from(wide), f64::from(high));
    let (out_w, out_h) = (width as f64, height as f64);
    let keys = &pane.keys;
    let same =
        |a: &Area, b: &Area| (a.width - b.width).abs() < 5e-4 && (a.height - b.height).abs() < 5e-4;
    let first = keys[0].area;
    if keys.iter().all(|k| same(&k.area, &first)) {
        // Enlarged first, then cut: a step of one pixel of the result can't
        // be seen, one of the camera's could.
        let (scale_x, scale_y) = (
            out_w / (f64::from(first.width) * wide),
            out_h / (f64::from(first.height) * high),
        );
        // Only what the crop passes over is enlarged.
        let reach = |from: &dyn Fn(&Area) -> f32, size: f32, side: f64| {
            let low = keys.iter().map(|k| from(&k.area)).fold(f32::MAX, f32::min);
            let top = keys.iter().map(|k| from(&k.area)).fold(0.0, f32::max) + size;
            let low = ((f64::from(low) * side / 2.0).floor() * 2.0 - 2.0).max(0.0);
            let top = ((f64::from(top) * side / 2.0).ceil() * 2.0 + 2.0).min(side);
            (low, (top - low).max(2.0))
        };
        let (x0, w0) = reach(&|a| a.x, first.width, wide);
        let (y0, h0) = reach(&|a| a.y, first.height, high);
        let larger_w = even(w0 * scale_x).max(width);
        let larger_h = even(h0 * scale_y).max(height);
        let x = moving(keys, t0, &|a| (f64::from(a.x) * wide - x0) * scale_x);
        let y = moving(keys, t0, &|a| (f64::from(a.y) * high - y0) * scale_y);
        return format!(
            "{input}crop={w0:.0}:{h0:.0}:{x0:.0}:{y0:.0},scale={larger_w}:{larger_h}:{SCALER},\
             crop={width}:{height}:'{x}':'{y}',setsar=1{output}"
        );
    }
    // The size changes as well: the picture is enlarged more or less from
    // moment to moment and laid behind a window.
    let height_at = moving(keys, t0, &|a| f64::from(a.height));
    let x = moving(keys, t0, &|a| f64::from(a.x));
    let y = moving(keys, t0, &|a| f64::from(a.y));
    let whole_h = format!("{out_h}/({height_at})");
    let whole_w = format!("{whole_h}*{:.6}", wide / high);
    let tag = output.trim_matches(['[', ']']);
    format!(
        "color=c=black:s={width}x{height}:r={fps}[{tag}under];\
         {input}scale=w='2*trunc(({whole_w})/2)':h='2*trunc(({whole_h})/2)':eval=frame:{SCALER}[{tag}large];\
         [{tag}under][{tag}large]overlay=x='-w*({x})':y='-h*({y})':eval=frame:shortest=1,setsar=1{output}"
    )
}

/// Everything that happens to the pictures of one piece, which come out at
/// `[v]`.
fn graph(piece: &Piece, rate: Rational, size: (u32, u32)) -> String {
    let fps = rate.ratio();
    let camera = piece.camera;
    let (width, height) = (f64::from(size.0), f64::from(size.1));
    // Where the first picture read belongs. The same to the picture for a
    // camera of the same rate, so that none is shown twice and none left out.
    let own = camera.rate.as_f64();
    let first = (piece.span.0 * own - 1e-6).ceil().max(0.0) / own;
    let late = (camera.clock.project(first) - piece.start) * rate.as_f64();
    let late = if (own - rate.as_f64()).abs() < 0.01 {
        late.round()
    } else {
        late
    } / rate.as_f64();
    let pace = match (camera.clock.pace - 1.0).abs() > 1e-7 {
        true => format!("*{:.9}", camera.clock.pace),
        false => String::new(),
    };
    let shown = camera.size;
    let mut graph = format!(
        "[0:v:0]setpts='(PTS-STARTPTS){pace}+({late:.6})/TB',fps={fps}:start_time=0,\
         tpad=stop=-1:stop_mode=clone,scale={}:{}:{SCALER},setsar=1,format=yuv420p",
        shown.0 / 2 * 2,
        shown.1 / 2 * 2
    );
    let shown = (shown.0 / 2 * 2, shown.1 / 2 * 2);
    let panes = &piece.composed.panes;
    let place = |pane: &Pane| {
        let at = |share: f32, side: f64| even(f64::from(share) * side);
        let (x, y) = (at(pane.place.x, width), at(pane.place.y, height));
        let right = at(pane.place.right(), width);
        let bottom = at(pane.place.bottom(), height);
        (x, y, right - x, bottom - y)
    };
    let blurred = piece.composed.blurred;
    let count = panes.len() + usize::from(blurred);
    if count == 1 {
        graph.push_str("[p0];");
    } else {
        graph.push_str(&format!(",split={count}"));
        (0..panes.len()).for_each(|n| graph.push_str(&format!("[p{n}]")));
        graph.push_str(if blurred { "[b];" } else { ";" });
    }
    for (number, pane) in panes.iter().enumerate() {
        let (_, _, w, h) = place(pane);
        let (from, to) = (format!("[p{number}]"), format!("[c{number}]"));
        graph.push_str(&pane_filter(
            pane,
            shown,
            (w, h),
            piece.start,
            &fps,
            (&from, &to),
        ));
        graph.push(';');
    }
    let (w, h) = size;
    if blurred {
        // Blurred small, which is quick, and then enlarged.
        let (small_w, small_h) = (even(width / 6.0), even(height / 6.0));
        graph.push_str(&format!(
            "[b]scale={small_w}:{small_h}:force_original_aspect_ratio=increase:flags=area,\
             crop={small_w}:{small_h},gblur=sigma={:.1},eq=brightness=-0.06,\
             scale={w}:{h}:flags=bilinear,setsar=1[under];",
            width.min(height) / 6.0 / 14.0
        ));
        let mut under = "under".to_owned();
        for (number, pane) in panes.iter().enumerate() {
            let (x, y, _, _) = place(pane);
            let next = match number + 1 == panes.len() {
                true => "v".to_owned(),
                false => format!("over{number}"),
            };
            graph.push_str(&format!("[{under}][c{number}]overlay={x}:{y}"));
            graph.push_str(&format!(",format=yuv420p[{next}];"));
            under = next;
        }
    } else if panes.len() == 1 {
        graph.push_str("[c0]format=yuv420p[v];");
    } else {
        let inputs: String = (0..panes.len()).map(|n| format!("[c{n}]")).collect();
        let stack = if panes[1].place.y > panes[0].place.y {
            "vstack"
        } else {
            "hstack"
        };
        graph.push_str(&format!(
            "{inputs}{stack}=inputs={},format=yuv420p[v];",
            panes.len()
        ));
    }
    graph.pop();
    graph
}

fn ffmpeg(request: &RenderRequest) -> ProcessSpec {
    ProcessSpec::new(&request.tools.ffmpeg)
        .in_background()
        .args(["-hide_banner", "-nostdin", "-y", "-loglevel", "error"])
}

/// The directed video. Whatever was made stays hidden until it was checked,
/// and is removed if this is stopped.
pub async fn render(request: &RenderRequest, report: &DirectorReporter) -> Result<PathBuf, String> {
    let (project, settings) = (&request.project, &request.settings);
    for camera in &project.cameras {
        if !tokio::fs::metadata(&camera.path)
            .await
            .is_ok_and(|f| f.is_file())
        {
            let name = crate::domain::media::file_name_lossy(&camera.path);
            return Err(format!("{name} was moved or deleted"));
        }
        if std::path::absolute(&camera.path).ok() == std::path::absolute(&request.output).ok() {
            return Err("The video would replace one it is made from. Choose another name.".into());
        }
    }
    let rate = project.rate(settings);
    let size = settings.shape.size(settings.short);
    let pieces = pieces(project, settings, rate)?;
    let all: u64 = pieces.iter().map(|p| p.frames).sum();
    let length = all as f64 / rate.as_f64();
    let show = |frames: f64| {
        let share = (frames / all as f64).clamp(0.0, 1.0);
        report.send(DirectorUpdate::Rendering {
            text: format!("Rendering {:.0}%", share * 100.0),
            fraction: share as f32,
        });
    };
    show(0.0);

    let make = async |encoder: &VideoEncoder| -> Result<PathBuf, String> {
        let work = OutputWorkspace::new(request.output.parent().unwrap_or(Path::new(".")))?;
        let mut list = String::from("ffconcat version 1.0\n");
        let mut done = 0u64;
        for (number, piece) in pieces.iter().enumerate() {
            let file = format!("shot{number}.mkv");
            let mut graph = graph(piece, rate, size);
            let label = encoder.finish_graph(&mut graph);
            let length = (piece.span.1 - piece.span.0).max(0.001);
            let spec = ffmpeg(request)
                .args(encoder.global_args())
                .args(["-progress", "pipe:1", "-nostats"])
                .args(["-ss", &format!("{:.6}", piece.span.0)])
                .args(["-t", &format!("{length:.6}")])
                .arg("-i")
                .arg(&piece.camera.path)
                .args(["-filter_complex", &graph, "-map", label, "-an", "-sn"])
                .args(["-frames:v", &piece.frames.to_string()])
                .args(match settings.quality {
                    Quality::High => encoder.codec_args(),
                    Quality::Small => encoder.small_codec_args(),
                })
                .args(output::keep_rate(Some(rate)))
                .arg(work.path(&file));
            tracing::debug!(command = %spec.display(), "Rendering a shot");
            let mut command = Command::from(spec.to_command());
            execute(&mut command, PATIENCE, |line| {
                if let Some(seconds) = rendered_seconds(line) {
                    let here = (seconds * rate.as_f64()).min(piece.frames as f64);
                    show(done as f64 + here);
                }
            })
            .await?;
            done += piece.frames;
            list.push_str(&format!(
                "file {file}\nduration {:.6}\n",
                piece.frames as f64 / rate.as_f64()
            ));
        }
        report.send(DirectorUpdate::Rendering {
            text: "Finishing".into(),
            fraction: 1.0,
        });
        tokio::fs::write(work.path("shots.txt"), list)
            .await
            .map_err(|e| e.to_string())?;
        // Run inside the folder with bare names: the concat reader treats its
        // list's path as a URL, so `#` or `?` in a folder name would break it.
        let mut spec = ffmpeg(request).args(["-f", "concat", "-i", "shots.txt"]);
        let master = project.cameras.get(project.master);
        if let Some(master) = master.filter(|m| !m.sounds.is_empty()) {
            let path = std::path::absolute(&master.path).map_err(|e| e.to_string())?;
            let (from, _) = project.span();
            let even = match settings.even_sound {
                true => ",loudnorm=I=-14:TP=-1.5:LRA=11",
                false => "",
            };
            spec = spec
                .args([
                    "-ss",
                    &format!("{from:.6}"),
                    "-t",
                    &format!("{length:.6}"),
                    "-i",
                ])
                .arg(path)
                .args(["-filter_complex"])
                .arg(format!(
                    "[1:a:{}]aresample=async=1:first_pts=0{even},aresample=48000,\
                     aformat=channel_layouts=stereo,apad,atrim=duration={length:.6}[a]",
                    master.track
                ))
                .args(["-map", "[a]", "-c:a", "aac", "-b:a", "192k"]);
        }
        let name = "directed.mp4";
        let spec =
            spec.args(["-map", "0:v:0", "-c:v", "copy"])
                .args(["-movflags", "+faststart", name]);
        let mut command = Command::from(spec.to_command());
        command.current_dir(work.directory.path());
        execute(&mut command, PATIENCE, |_| {}).await?;

        let staged = work.path(name);
        let media = output::verify(&request.tools.ffprobe, &staged, None, false).await?;
        if media.resolution() != Some(size) {
            return Err(format!("the video is not {}×{}", size.0, size.1));
        }
        if master.is_some_and(|m| !m.sounds.is_empty()) && !media.has_audio() {
            return Err("the video has no sound".into());
        }
        let actual = media.duration.map_or(0.0, |d| d.as_secs_f64());
        if (actual - length).abs() > 0.25 {
            return Err(format!(
                "the video is {actual:.2} s long and not {length:.2} s"
            ));
        }
        work.publish(&staged, &request.output)
    };
    let mut tries = Tries::start(&request.tools.ffmpeg).await;
    loop {
        let made = make(tries.encoder()).await;
        if !tries.again(&made) {
            break made;
        }
    }
}
