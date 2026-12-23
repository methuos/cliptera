//! The models that take a webcam's background away, run by ONNX Runtime on
//! the processor.

use std::sync::Arc;

use ort::session::Session;
use ort::value::{DynValue, Tensor};
use serde::Deserialize;

use super::Files;
use crate::domain::cutout::{likely, look_ratio, resized, whole, Area};
use crate::infrastructure::onnx_runtime;

/// Four are twice as quick, but the computer is then slow at all else.
pub(super) const THREADS: usize = 2;

/// A model that is ready, and its weights when they were given to it: it goes
/// on reading them.
struct Model {
    session: Session,
    _weights: Option<Arc<[u8]>>,
}

impl std::ops::Deref for Model {
    type Target = Session;

    fn deref(&self) -> &Session {
        &self.session
    }
}

impl std::ops::DerefMut for Model {
    fn deref_mut(&mut self) -> &mut Session {
        &mut self.session
    }
}

/// `weights`: the name the model has for the file its weights are in, when
/// they are given here.
fn open(
    files: &Files,
    model: &str,
    weights: Option<(String, Arc<[u8]>)>,
    threads: usize,
) -> Result<Model, String> {
    let runtime = onnx_runtime::load(&files.library)?;
    let kept = weights.as_ref().map(|(_, weights)| weights.clone());
    let session = (|| {
        let mut builder = Session::builder(runtime)?
            .with_intra_threads(threads)?
            // Waiting for the next picture must not keep a core busy.
            .with_intra_op_spinning(false)?;
        if let Some((name, weights)) = weights {
            builder = builder.with_external_initializer_file_in_memory(name, weights)?;
        }
        builder.commit_from_file(files.home.join(model))
    })()
    .map_err(|e: ort::Error| format!("{model}: {e}"))?;
    Ok(Model {
        session,
        _weights: kept,
    })
}

/// Red, then green, then blue of a picture with three bytes a pixel.
fn planes(rgb: &[u8], value: impl Fn(usize, f32) -> f32) -> Vec<f32> {
    let pixels = rgb.len() / 3;
    let mut planes = vec![0f32; pixels * 3];
    for (at, pixel) in rgb.as_chunks::<3>().0.iter().enumerate() {
        for (plane, byte) in pixel.iter().enumerate() {
            planes[plane * pixels + at] = value(plane, f32::from(*byte) / 255.0);
        }
    }
    planes
}

/// Finds people, with Robust Video Matting.
pub(super) struct People(Model);

impl People {
    pub(super) fn open(files: &Files) -> Result<Self, String> {
        Ok(Self(open(files, super::PEOPLE, None, THREADS)?))
    }

    /// How much of each pixel is a person, 0 to 1.
    pub(super) fn find(&mut self, rgb: &[u8], size: (u32, u32)) -> Result<Vec<f32>, String> {
        self.look(rgb, size).map_err(|e| e.to_string())
    }

    fn look(&mut self, rgb: &[u8], (width, height): (u32, u32)) -> ort::Result<Vec<f32>> {
        let planes = planes(rgb, |_, value| value);
        let picture = Tensor::from_array(([1, 3, height as usize, width as usize], planes))?;
        let ratio = Tensor::from_array(([1usize], vec![look_ratio(width, height)]))?;
        let nothing =
            || Tensor::from_array(([1usize, 1, 1, 1], vec![0f32])).map(|tensor| tensor.into_dyn());
        let mut memory: [DynValue; 4] = [nothing()?, nothing()?, nothing()?, nothing()?];
        // It knows more the more often it has seen a picture.
        for look in 0.. {
            let mut found = self.0.run(ort::inputs![
                "src" => &picture,
                "r1i" => &memory[0],
                "r2i" => &memory[1],
                "r3i" => &memory[2],
                "r4i" => &memory[3],
                "downsample_ratio" => &ratio,
            ])?;
            if look == 2 {
                return Ok(found["pha"].try_extract_tensor::<f32>()?.1.to_vec());
            }
            let mut kept = |name| take(&mut found, name);
            memory = [kept("r1o")?, kept("r2o")?, kept("r3o")?, kept("r4o")?];
        }
        Ok(Vec::new())
    }
}

fn take(found: &mut ort::session::SessionOutputs, name: &str) -> ort::Result<DynValue> {
    found
        .remove(name)
        .ok_or_else(|| ort::Error::new(format!("the model gave no {name}")))
}

/// The side of the picture [`Shapes`] looks at, in pixels.
pub(super) const SHAPES_SIDE: u32 = 1024;
/// And of the shapes it sees.
const SEEN_SIDE: usize = 256;

/// Finds the shape of anything, with EdgeTAM.
pub(super) struct Shapes {
    see: Model,
    outline: Model,
}

impl Shapes {
    pub(super) fn open(files: &Files) -> Result<Self, String> {
        Ok(Self {
            see: open(files, super::SEE, None, THREADS)?,
            outline: open(files, super::OUTLINE, None, THREADS)?,
        })
    }

    /// The likeliest streamer in a webcam: how likely, and what is inside
    /// their shape, at `size`. `rgb` is [`SHAPES_SIDE`] on both sides and
    /// shows a little more than the webcam, which is at `webcam`, in shares
    /// of it: left, top, right and bottom.
    pub(super) fn streamer(
        &mut self,
        rgb: &[u8],
        webcam: [f32; 4],
        size: (u32, u32),
    ) -> Result<Option<(f32, Vec<bool>)>, String> {
        let seen = self.look(rgb, webcam).map_err(|e| e.to_string())?;
        let [left, top, right, bottom] =
            webcam.map(|at| (at * SEEN_SIDE as f32).round().max(0.0) as usize);
        let area: Area = (left, top, right.min(SEEN_SIDE), bottom.min(SEEN_SIDE));
        let mut logits = Vec::new();
        let mut shapes = Vec::new();
        for (quality, shape) in seen {
            if let Some(likely) = likely(&shape, SEEN_SIDE, quality, area) {
                shapes.push((likely, shape.iter().map(|l| *l > 0.0).collect::<Vec<_>>()));
                logits.push(shape);
            }
        }
        Ok(whole(&shapes).map(|chosen| {
            let size = (size.0 as usize, size.1 as usize);
            let shape = resized(&logits[chosen], SEEN_SIDE, area, size);
            (
                shapes[chosen].0,
                shape.into_iter().map(|l| l > 0.0).collect(),
            )
        }))
    }

    /// The shapes at points all over the webcam, three at each, and how well
    /// they fit.
    fn look(&mut self, rgb: &[u8], webcam: [f32; 4]) -> ort::Result<Vec<(f32, Vec<f32>)>> {
        const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
        const SPREAD: [f32; 3] = [0.229, 0.224, 0.225];
        const ACROSS: [f32; 3] = [0.25, 0.5, 0.75];
        const DOWN: [f32; 3] = [0.3, 0.55, 0.8];
        let side = SHAPES_SIDE as usize;
        let planes = planes(rgb, |plane, value| (value - MEAN[plane]) / SPREAD[plane]);
        let mut found = self.see.run(ort::inputs![
            "pixel_values" => Tensor::from_array(([1, 3, side, side], planes))?,
        ])?;
        let seen = [
            take(&mut found, "image_embeddings.0")?,
            take(&mut found, "image_embeddings.1")?,
            take(&mut found, "image_embeddings.2")?,
        ];
        drop(found);
        let [left, top, right, bottom] = webcam;
        let mut shapes = Vec::new();
        for down in DOWN {
            for across in ACROSS {
                let point = vec![
                    (left + across * (right - left)) * side as f32,
                    (top + down * (bottom - top)) * side as f32,
                ];
                let found = self.outline.run(ort::inputs![
                    "input_points" => Tensor::from_array(([1usize, 1, 1, 2], point))?,
                    "input_labels" => Tensor::from_array(([1usize, 1, 1], vec![1i64]))?,
                    "input_boxes" => Tensor::<f32>::new(&ort::memory::Allocator::default(), [1usize, 0, 4])?,
                    "image_embeddings.0" => &seen[0],
                    "image_embeddings.1" => &seen[1],
                    "image_embeddings.2" => &seen[2],
                ])?;
                let quality = found["iou_scores"].try_extract_tensor::<f32>()?.1;
                let masks = found["pred_masks"].try_extract_tensor::<f32>()?.1;
                let masks = masks.as_chunks::<{ SEEN_SIDE * SEEN_SIDE }>().0.iter();
                shapes.extend(quality.iter().copied().zip(masks.map(|mask| mask.to_vec())));
            }
        }
        Ok(shapes)
    }
}

/// What the follower remembers of one picture.
struct Memory {
    /// 64 rows, one value for each place.
    key: Vec<f32>,
    shrinkage: Vec<f32>,
    value: Vec<f32>,
    mask: Vec<f32>,
}

/// A picture is remembered every so many looks,
const REMEMBERED: u32 = 5;
/// and so many of the last ones, beside the first.
const MEMORIES: usize = 4;

/// Follows the one shown to it from picture to picture, with Cutie: its
/// loop for one object.
pub(super) struct Follower {
    pictures: Model,
    masks: Model,
    compare: Model,
    object: Model,
    draw: Model,
}

/// The one followed, and what is remembered of them.
pub(super) struct Followed {
    /// Of the pictures, which 16 divides.
    size: (usize, usize),
    places: DynValue,
    sensory: DynValue,
    first: Memory,
    last: Vec<Memory>,
    /// The sum over what is remembered: 16 rows of 256 values and a weight.
    object: Vec<f64>,
    mask: Vec<f32>,
    looks: u32,
}

impl Followed {
    /// Of the masks.
    pub(super) fn width(&self) -> usize {
        self.size.0
    }
}

const ROWS: usize = 16;
const VALUES: usize = 256;

impl Follower {
    pub(super) fn open(files: &Files, threads: usize) -> Result<Self, String> {
        let weights = Weights::read(files)?;
        let part = |name: &str| {
            let weights = weights.of(name)?;
            let weights = weights.map(|weights| (format!("{name}.data"), weights));
            open(files, &format!("{name}.onnx"), weights, threads)
        };
        Ok(Self {
            pictures: part("image_encoder")?,
            masks: part("mask_encoder")?,
            compare: part("pixel_readout")?,
            object: part("object_transformer")?,
            draw: part("decoder")?,
        })
    }

    /// Follows what is inside `shape` from now on.
    pub(super) fn follow(
        &mut self,
        rgb: &[u8],
        size: (u32, u32),
        shape: &[bool],
    ) -> Result<Followed, String> {
        let size = (size.0 as usize, size.1 as usize);
        let mask = shape.iter().map(|inside| f32::from(*inside)).collect();
        self.begin(rgb, size, mask).map_err(|e| e.to_string())
    }

    fn begin(&mut self, rgb: &[u8], size: (usize, usize), mask: Vec<f32>) -> ort::Result<Followed> {
        let (w, h) = (size.0 / 16, size.1 / 16);
        let empty = || Tensor::from_array(([1, 1, VALUES, h, w], vec![0f32; VALUES * h * w]));
        let places = Tensor::from_array(([h, w, VALUES], places(w, h)))?.into_dyn();
        let picture = picture(rgb, size)?;
        let mut seen = self.pictures.run(ort::inputs!["image" => &picture])?;
        let pixels = take(&mut seen, "pix_feat")?;
        let mut object = vec![0.0; ROWS * (VALUES + 1)];
        let (first, _) = remember(
            &mut self.masks,
            Seen {
                picture: &picture,
                pixels: &pixels,
                key: &seen["key"],
                shrinkage: &seen["shrinkage"],
            },
            (&empty()?.into_dyn(), &places),
            (&mask, size),
            &mut object,
        )?;
        drop(seen);
        Ok(Followed {
            size,
            places,
            sensory: empty()?.into_dyn(),
            first,
            last: Vec::new(),
            object,
            mask,
            looks: 0,
        })
    }

    /// How much of each pixel of the next picture is the one followed, 0 to
    /// 1; the picture is as large as the first.
    pub(super) fn find(&mut self, one: &mut Followed, rgb: &[u8]) -> Result<Vec<f32>, String> {
        self.look(one, rgb).map_err(|e| e.to_string())
    }

    fn look(&mut self, one: &mut Followed, rgb: &[u8]) -> ort::Result<Vec<f32>> {
        let (width, height) = one.size;
        let (w, h) = (width / 16, height / 16);
        let picture = picture(rgb, one.size)?;
        let mut seen = self.pictures.run(ort::inputs!["image" => &picture])?;
        let pixels = take(&mut seen, "pix_feat")?;

        let memories: Vec<&Memory> = std::iter::once(&one.first).chain(&one.last).collect();
        let spots = w * h;
        let all = spots * memories.len();
        let together = |part: fn(&Memory) -> &Vec<f32>| -> Vec<f32> {
            memories.iter().flat_map(|m| part(m)).copied().collect()
        };
        let key: Vec<f32> = (0..64)
            .flat_map(|row| {
                let rows = memories
                    .iter()
                    .map(move |m| &m.key[row * spots..(row + 1) * spots]);
                rows.flatten().copied()
            })
            .collect();
        let mut matched = self.compare.run(ort::inputs![
            "mem_key" => Tensor::from_array(([64, all], key))?,
            "mem_shrinkage" => Tensor::from_array(([1, all], together(|m| &m.shrinkage)))?,
            "mem_value" => Tensor::from_array(([all, VALUES], together(|m| &m.value)))?,
            "mem_mask" => Tensor::from_array(([all, 1], together(|m| &m.mask)))?,
            "key" => &seen["key"],
            "selection" => &seen["selection"],
        ])?;
        let visual = take(&mut matched, "visual")?;
        let object = one
            .object
            .as_chunks::<{ VALUES + 1 }>()
            .0
            .iter()
            .flat_map(|row| {
                let weight = row[VALUES] + 1e-4;
                row[..VALUES].iter().map(move |v| (v / weight) as f32)
            });
        let object: Vec<f32> = object.collect();
        let last = Tensor::from_array(([1, 1, h, w], smaller(&one.mask, one.size)))?;
        let mut read = self.object.run(ort::inputs![
            "visual" => &visual,
            "pix_feat" => &pixels,
            "sensory" => &one.sensory,
            "last_mask" => last,
            "obj_values" => Tensor::from_array(([ROWS, VALUES], object))?,
            "pe" => &one.places,
        ])?;
        let readout = take(&mut read, "pixel_out")?;
        let mut drawn = self.draw.run(ort::inputs![
            "f8" => &seen["f8"],
            "f4" => &seen["f4"],
            "readout" => &readout,
            "sensory" => &one.sensory,
        ])?;
        let sensory = take(&mut drawn, "sensory_out")?;
        let logits = drawn["logits"].try_extract_tensor::<f32>()?.1;
        // Against its opposite, the background.
        let logits: Vec<f32> = logits.iter().map(|l| 2.0 * l.clamp(-16.0, 16.0)).collect();
        let (small, down) = (width / 4, height / 4);
        let mask: Vec<f32> = resized(&logits, small, (0, 0, small, down), one.size)
            .into_iter()
            .map(|l| 1.0 / (1.0 + (-l).exp()))
            .collect();
        one.sensory = sensory;
        one.looks += 1;
        // Nothing is learnt from pictures without the one followed.
        if one.looks.is_multiple_of(REMEMBERED) && mask.iter().any(|a| *a > 0.5) {
            let (memory, sensory) = remember(
                &mut self.masks,
                Seen {
                    picture: &picture,
                    pixels: &pixels,
                    key: &seen["key"],
                    shrinkage: &seen["shrinkage"],
                },
                (&one.sensory, &one.places),
                (&mask, one.size),
                &mut one.object,
            )?;
            one.sensory = sensory;
            one.last.push(memory);
            if one.last.len() > MEMORIES {
                one.last.remove(0);
            }
        }
        one.mask.clone_from(&mask);
        Ok(mask)
    }
}

fn picture(rgb: &[u8], (width, height): (usize, usize)) -> ort::Result<DynValue> {
    let planes = planes(rgb, |_, value| value);
    Ok(Tensor::from_array(([1, 3, height, width], planes))?.into_dyn())
}

/// What the model saw in a picture.
struct Seen<'a> {
    picture: &'a DynValue,
    pixels: &'a DynValue,
    key: &'a DynValue,
    shrinkage: &'a DynValue,
}

fn remember(
    masks: &mut Session,
    seen: Seen,
    (sensory, places): (&DynValue, &DynValue),
    (mask, size): (&[f32], (usize, usize)),
    object: &mut [f64],
) -> ort::Result<(Memory, DynValue)> {
    let whole = Tensor::from_array(([1, 1, size.1, size.0], mask.to_vec()))?;
    let mut found = masks.run(ort::inputs![
        "image" => seen.picture,
        "pix_feat" => seen.pixels,
        "sensory" => sensory,
        "mask" => whole,
        "pe" => places,
    ])?;
    let summary = found["summaries"].try_extract_tensor::<f32>()?.1;
    let rows = summary.as_chunks::<{ VALUES + 1 }>().0;
    for (sum, row) in object
        .as_chunks_mut::<{ VALUES + 1 }>()
        .0
        .iter_mut()
        .zip(rows)
    {
        let weight = f64::from(row[VALUES]);
        for (sum, value) in sum.iter_mut().zip(&row[..VALUES]) {
            *sum += f64::from(*value) * (weight + 1e-4);
        }
        sum[VALUES] += weight;
    }
    let values = |value: &DynValue| -> ort::Result<Vec<f32>> {
        Ok(value.try_extract_tensor::<f32>()?.1.to_vec())
    };
    let memory = Memory {
        key: values(seen.key)?,
        shrinkage: values(seen.shrinkage)?,
        value: values(&found["value"])?,
        mask: smaller(mask, size),
    };
    Ok((memory, take(&mut found, "sensory_out")?))
}

/// The average of every 16 by 16 pixels.
fn smaller(mask: &[f32], (width, height): (usize, usize)) -> Vec<f32> {
    let (w, h) = (width / 16, height / 16);
    let mut small = vec![0f32; w * h];
    for (at, alpha) in mask.iter().enumerate() {
        small[at / width / 16 * w + at % width / 16] += alpha / 256.0;
    }
    small
}

/// Where each place is in the picture, as the model is told it.
fn places(w: usize, h: usize) -> Vec<f32> {
    const HALF: usize = VALUES / 2;
    let line = |n: usize| -> Vec<[f32; HALF]> {
        let last = (n - 1) as f32 + 1e-6;
        (0..n)
            .map(|at| {
                let at = at as f32 / last * 32.0;
                std::array::from_fn(|i| {
                    let wave = at / 128f32.powf((i / 2 * 2) as f32 / HALF as f32);
                    if i % 2 == 0 {
                        wave.sin()
                    } else {
                        wave.cos()
                    }
                })
            })
            .collect()
    };
    let (across, down) = (line(w), line(h));
    let mut places = Vec::with_capacity(w * h * VALUES);
    for row in &down {
        for column in &across {
            places.extend_from_slice(column);
            places.extend_from_slice(row);
        }
    }
    places
}

/// The follower's weights, which come as one file of bytes with their scales.
struct Weights {
    list: List,
    bytes: Vec<u8>,
}

#[derive(Deserialize)]
struct List {
    graphs: std::collections::HashMap<String, Graph>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Graph {
    data_bytes: usize,
    tensors: Vec<Weight>,
}

#[derive(Deserialize)]
#[serde(tag = "q", rename_all = "lowercase")]
enum Weight {
    Raw {
        off: usize,
        bytes: usize,
        src: usize,
    },
    Int8 {
        off: usize,
        n: usize,
        rows: usize,
        scales: usize,
        src: usize,
    },
}

impl Weights {
    fn read(files: &Files) -> Result<Self, String> {
        let read =
            |name: &str| std::fs::read(files.home.join(name)).map_err(|e| format!("{name}: {e}"));
        Ok(Self {
            list: serde_json::from_slice(&read(super::LIST)?).map_err(|e| e.to_string())?,
            bytes: read(super::WEIGHTS)?,
        })
    }

    /// One model's, as it looks for them in its own file.
    fn of(&self, name: &str) -> Result<Option<Arc<[u8]>>, String> {
        let wrong = || format!("the weights of {name} don't fit");
        let graph = self.list.graphs.get(name).ok_or_else(wrong)?;
        if graph.data_bytes == 0 {
            return Ok(None);
        }
        // Hundreds of megabytes, nearly all never touched: the system gives
        // zeroed memory only where something is written.
        let file = Arc::<[u8]>::new_zeroed_slice(graph.data_bytes);
        // SAFETY: zeroes are bytes.
        let mut file = unsafe { file.assume_init() };
        let to = Arc::get_mut(&mut file).ok_or_else(wrong)?;
        for weight in &graph.tensors {
            match *weight {
                Weight::Raw { off, bytes, src } => {
                    let from = self.bytes.get(src..src + bytes).ok_or_else(wrong)?;
                    let to = to.get_mut(off..off + bytes).ok_or_else(wrong)?;
                    to.copy_from_slice(from);
                }
                Weight::Int8 {
                    off,
                    n,
                    rows,
                    scales,
                    src,
                } => {
                    let from = self.bytes.get(src..src + n).ok_or_else(wrong)?;
                    let scales = self
                        .bytes
                        .get(scales..scales + rows * 4)
                        .ok_or_else(wrong)?;
                    let to = to.get_mut(off..off + n * 4).ok_or_else(wrong)?;
                    let row = n
                        .checked_div(rows)
                        .filter(|row| *row > 0)
                        .ok_or_else(wrong)?;
                    let lines = to.chunks_exact_mut(row * 4).zip(from.chunks_exact(row));
                    for ((to, from), scale) in lines.zip(scales.as_chunks::<4>().0) {
                        let scale = f32::from_le_bytes(*scale);
                        for (to, value) in to.as_chunks_mut::<4>().0.iter_mut().zip(from) {
                            *to = (f32::from(*value as i8) * scale).to_le_bytes();
                        }
                    }
                }
            }
        }
        Ok(Some(file))
    }
}
