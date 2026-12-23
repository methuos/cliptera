//! YuNet (Wu et al., 2023; OpenCV Zoo): finds the faces in a picture, with
//! their eyes, nose and corners of the mouth.

use ort::session::Session;
use ort::value::Tensor;

use crate::domain::director::{Area, Face};

/// Both sides of the picture it looks at, in pixels.
pub const SIDE: usize = 640;
const STRIDES: [(usize, [&str; 4]); 3] = [
    (8, ["cls_8", "obj_8", "bbox_8", "kps_8"]),
    (16, ["cls_16", "obj_16", "bbox_16", "kps_16"]),
    (32, ["cls_32", "obj_32", "bbox_32", "kps_32"]),
];
/// Less likely faces aren't reported.
const SURE: f32 = 0.6;
/// Two finds that share more than this are one face.
const SAME: f32 = 0.3;

/// The faces in a picture of blue, green and red planes, [`SIDE`] on both
/// sides, of which the top left `width` by `height` pixels show something.
pub fn find(
    session: &mut Session,
    planes: Vec<f32>,
    (width, height): (usize, usize),
) -> ort::Result<Vec<Face>> {
    let picture = Tensor::from_array(([1usize, 3, SIDE, SIDE], planes))?;
    let found = session.run(ort::inputs!["input" => picture])?;
    let mut faces = Vec::new();
    let (wide, high) = (width as f32, height as f32);
    for (stride, names) in STRIDES {
        let mut read = Vec::with_capacity(4);
        for name in names {
            read.push(found[name].try_extract_tensor::<f32>()?.1);
        }
        let across = SIDE / stride;
        for (at, (class, object)) in read[0].iter().zip(read[1]).enumerate() {
            let sure = (class.clamp(0.0, 1.0) * object.clamp(0.0, 1.0)).sqrt();
            if sure < SURE {
                continue;
            }
            let (column, row) = ((at % across) as f32, (at / across) as f32);
            let step = stride as f32;
            let place = &read[2][at * 4..at * 4 + 4];
            let (w, h) = (place[2].exp() * step, place[3].exp() * step);
            let (x, y) = ((column + place[0]) * step, (row + place[1]) * step);
            let marks = &read[3][at * 10..at * 10 + 10];
            faces.push(Face {
                area: Area {
                    x: (x - w / 2.0) / wide,
                    y: (y - h / 2.0) / high,
                    width: w / wide,
                    height: h / high,
                },
                marks: std::array::from_fn(|mark| {
                    (
                        (marks[mark * 2] + column) * step / wide,
                        (marks[mark * 2 + 1] + row) * step / high,
                    )
                }),
                sure,
            });
        }
    }
    faces.sort_by(|a, b| b.sure.total_cmp(&a.sure));
    let mut kept: Vec<Face> = Vec::new();
    for face in faces {
        if kept
            .iter()
            .all(|other| other.area.shared(&face.area) < SAME)
        {
            kept.push(face);
        }
    }
    Ok(kept)
}
