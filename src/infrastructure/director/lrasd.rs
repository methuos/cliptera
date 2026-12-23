//! LR-ASD (Liao et al., IJCV 2025), which tells from a face's movements and
//! the sound whether that face is speaking. Its authors publish trained
//! weights and the network as a program for another runtime; the network is
//! put together here, from the weights, for ONNX Runtime.
//!
//! Films of a face are looked at as many pictures beside each other, not as
//! one block: the sums are the same, and ONNX Runtime is much quicker at it.

use std::collections::HashMap;

use super::checkpoint::Weights;
use super::onnx::{Network, Setting};

/// How many numbers describe a moment of a face, or of the sound.
pub const FEATURES: usize = 128;
/// Both sides of the picture of a face, in pixels.
pub const FACE_SIDE: usize = 112;
/// How many numbers describe the sound at a moment, and how many moments of
/// sound go with a picture.
pub const TONES: usize = 13;
pub const TONES_A_PICTURE: usize = 4;

/// The network's three parts as ONNX files: what a face does, what is heard,
/// and whether they go together.
pub struct Parts {
    pub face: Vec<u8>,
    pub sound: Vec<u8>,
    pub together: Vec<u8>,
}

struct Builder<'a> {
    weights: &'a HashMap<String, Weights>,
    network: Network,
}

impl Builder<'_> {
    fn get(&self, name: &str) -> Result<&Weights, String> {
        self.weights
            .get(name)
            .ok_or_else(|| format!("the weights have no {name}"))
    }

    /// A convolution with the normalization that follows it worked into its
    /// weights. `kernel`, `stride` and `around` are down, then across.
    fn convolution(
        &mut self,
        input: &str,
        (convolution, norm): (&str, &str),
        kernel: &[i64],
        stride: &[i64],
        around: &[i64],
    ) -> Result<String, String> {
        const LEAST: f32 = 0.001;
        let weights = self.get(&format!("{convolution}.weight"))?;
        let (out, into) = (weights.shape[0], weights.shape[1]);
        let mut values = weights.values.clone();
        let each = values.len() / out;
        if each as i64 != into as i64 * kernel.iter().product::<i64>() {
            return Err(format!("{convolution} has an unexpected shape"));
        }
        let part = |part: &str| self.get(&format!("{norm}.{part}")).map(|w| &w.values);
        let (scale, shift) = (part("weight")?, part("bias")?);
        let (mean, spread) = (part("running_mean")?, part("running_var")?);
        let mut bias = Vec::with_capacity(out);
        for (channel, values) in values.chunks_mut(each).enumerate() {
            let scale = scale[channel] / (spread[channel] + LEAST).sqrt();
            values.iter_mut().for_each(|value| *value *= scale);
            bias.push(shift[channel] - mean[channel] * scale);
        }
        let mut shape = vec![out, into];
        shape.extend(kernel.iter().map(|size| *size as usize));
        let weights = self.network.weights(&shape, &values);
        let bias = self.network.weights(&[out], &bias);
        let both_ends = [around, around].concat();
        Ok(self.network.step(
            "Conv",
            &[input, &weights, &bias],
            &[
                ("kernel_shape", Setting::Many(kernel)),
                ("strides", Setting::Many(stride)),
                ("pads", Setting::Many(&both_ends)),
            ],
        ))
    }

    fn active(&mut self, input: String) -> String {
        self.network.step("Relu", &[&input], &[])
    }

    fn reshape(&mut self, input: &str, sizes: &[i64]) -> String {
        let sizes = self.network.sizes(sizes);
        self.network.step("Reshape", &[input, &sizes], &[])
    }

    fn turn(&mut self, input: &str, order: &[i64]) -> String {
        self.network
            .step("Transpose", &[input], &[("perm", Setting::Many(order))])
    }

    /// One block for a face: across each picture, then over time. `side` is
    /// that of its pictures.
    fn face_block(
        &mut self,
        input: &str,
        block: usize,
        channels: i64,
        side: i64,
        halved: bool,
    ) -> Result<String, String> {
        let name = |part: &str| format!("model.visualEncoder.block{block}.{part}");
        let stride = if halved { [2, 2] } else { [1, 1] };
        let mut x = input.to_owned();
        for (number, size, stride) in [(1, 5, stride), (2, 3, [1, 1])] {
            let names = (
                name(&format!("s_{number}")),
                name(&format!("s_norm_{number}")),
            );
            let around = [(size - 1) / 2; 2];
            x = self.convolution(&x, (&names.0, &names.1), &[size; 2], &stride, &around)?;
            x = self.active(x);
        }
        // From pictures in a row to one picture of time by place.
        x = self.reshape(&x, &[-1, channels, side * side]);
        x = self.turn(&x, &[1, 0, 2]);
        x = self.reshape(&x, &[1, channels, -1, side * side]);
        for (number, size) in [(1, 5), (2, 3)] {
            let names = (
                name(&format!("t_{number}")),
                name(&format!("t_norm_{number}")),
            );
            let around = [(size - 1) / 2, 0];
            x = self.convolution(&x, (&names.0, &names.1), &[size, 1], &[1, 1], &around)?;
            x = self.active(x);
        }
        x = self.reshape(&x, &[channels, -1, side * side]);
        x = self.turn(&x, &[1, 0, 2]);
        Ok(self.reshape(&x, &[-1, channels, side, side]))
    }

    fn face(mut self) -> Result<Vec<u8>, String> {
        let scale = self.network.weights(&[1], &[1.0 / 255.0 / 0.1688]);
        let shift = self.network.weights(&[1], &[0.4161 / 0.1688]);
        let x = self.network.step("Mul", &["faces", &scale], &[]);
        let mut x = self.network.step("Sub", &[&x, &shift], &[]);
        for (block, channels, side) in [(1, 32, 56), (2, 64, 28), (3, 128, 14)] {
            x = self.face_block(&x, block, channels, side, block == 1)?;
            if block < 3 {
                x = self.network.step(
                    "MaxPool",
                    &[&x],
                    &[
                        ("kernel_shape", Setting::Many(&[3, 3])),
                        ("strides", Setting::Many(&[2, 2])),
                        ("pads", Setting::Many(&[1, 1, 1, 1])),
                    ],
                );
            }
        }
        let x = self.network.step("GlobalMaxPool", &[&x], &[]);
        let sizes = self.network.sizes(&[-1, FEATURES as i64]);
        self.network
            .named("Reshape", &[&x, &sizes], &[], "face_features");
        let side = Some(FACE_SIDE as i64);
        Ok(self.network.finish(
            "face",
            &[("faces", &[None, Some(1), side, side])],
            &[("face_features", &[None, Some(FEATURES as i64)])],
        ))
    }

    fn sound(mut self) -> Result<Vec<u8>, String> {
        let mut x = self.turn("tones", &[1, 0]);
        x = self.reshape(&x, &[1, 1, TONES as i64, -1]);
        for block in 1..=3 {
            let name = |part: &str| format!("model.audioEncoder.block{block}.{part}");
            for (kind, number, kernel) in [
                ("m", 1, [5, 1]),
                ("m", 2, [3, 1]),
                ("t", 1, [1, 5]),
                ("t", 2, [1, 3]),
            ] {
                let names = (
                    name(&format!("{kind}_{number}")),
                    name(&format!("{kind}_norm_{number}")),
                );
                let around = kernel.map(|size| (size - 1) / 2);
                x = self.convolution(&x, (&names.0, &names.1), &kernel, &[1, 1], &around)?;
                x = self.active(x);
            }
            if block < 3 {
                x = self.network.step(
                    "MaxPool",
                    &[&x],
                    &[
                        ("kernel_shape", Setting::Many(&[1, 3])),
                        ("strides", Setting::Many(&[1, 2])),
                        ("pads", Setting::Many(&[0, 1, 0, 1])),
                    ],
                );
            }
        }
        let x = self.network.step(
            "ReduceMean",
            &[&x],
            &[
                ("axes", Setting::Many(&[0, 2])),
                ("keepdims", Setting::One(0)),
            ],
        );
        self.network.named(
            "Transpose",
            &[&x],
            &[("perm", Setting::Many(&[1, 0]))],
            "sound_features",
        );
        Ok(self.network.finish(
            "sound",
            &[("tones", &[None, Some(TONES as i64)])],
            &[("sound_features", &[None, Some(FEATURES as i64)])],
        ))
    }

    /// Weighs each of the numbers by all of them. Numbers, then time.
    fn attention(&mut self, input: &str, name: &str) -> Result<String, String> {
        let names = (format!("{name}.attention"), format!("{name}.bn"));
        let x = self.convolution(input, (&names.0, &names.1), &[1], &[1], &[0])?;
        let x = self.network.step("Sigmoid", &[&x], &[]);
        Ok(self.network.step("Mul", &[input, &x], &[]))
    }

    /// A layer that remembers, through time one way or the other.
    fn memory(&mut self, input: &str, name: &str, way: &str) -> Result<String, String> {
        let hidden = FEATURES / 2;
        // Its three sets of weights come in another order than ONNX's.
        let reordered = |weights: &Weights| {
            let each = weights.values.len() / 3;
            let set = |at: usize| weights.values[at * each..(at + 1) * each].iter().copied();
            set(1).chain(set(0)).chain(set(2)).collect::<Vec<_>>()
        };
        let part = |part: &str| self.get(&format!("model.detector.{name}.{part}"));
        let seen = reordered(part("weight_ih_l0")?);
        let kept = reordered(part("weight_hh_l0")?);
        let bias = [
            reordered(part("bias_ih_l0")?),
            reordered(part("bias_hh_l0")?),
        ]
        .concat();
        let seen = self.network.weights(&[1, 3 * hidden, 2 * FEATURES], &seen);
        let kept = self.network.weights(&[1, 3 * hidden, hidden], &kept);
        let bias = self.network.weights(&[1, 6 * hidden], &bias);
        let x = self.network.step(
            "GRU",
            &[input, &seen, &kept, &bias],
            &[
                ("hidden_size", Setting::One(hidden as i64)),
                ("linear_before_reset", Setting::One(1)),
                ("direction", Setting::Text(way)),
            ],
        );
        Ok(self.reshape(&x, &[-1, hidden as i64]))
    }

    fn together(mut self) -> Result<Vec<u8>, String> {
        let side_by_side = [("axis", Setting::One(1))];
        let both = ["sound_features", "face_features"];
        let x = self.network.step("Concat", &both, &side_by_side);
        let x = self.turn(&x, &[1, 0]);
        let x = self.reshape(&x, &[1, 2 * FEATURES as i64, -1]);
        let x = self.attention(&x, "model.fusion")?;
        let x = self.turn(&x, &[2, 0, 1]);
        let forward = self.memory(&x, "gru_forward", "forward")?;
        let backward = self.memory(&x, "gru_backward", "reverse")?;
        let x = self
            .network
            .step("Concat", &[&forward, &backward], &side_by_side);
        let x = self.turn(&x, &[1, 0]);
        let x = self.reshape(&x, &[1, FEATURES as i64, -1]);
        let x = self.attention(&x, "model.detector.attention")?;
        let x = self.reshape(&x, &[FEATURES as i64, -1]);
        let x = self.turn(&x, &[1, 0]);
        let last = self.get("lossAV.FC.weight")?.values.clone();
        let bias = self.get("lossAV.FC.bias")?.values.clone();
        let last = self.network.weights(&[2, FEATURES], &last);
        let bias = self.network.weights(&[2], &bias);
        self.network.named(
            "Gemm",
            &[&x, &last, &bias],
            &[("transB", Setting::One(1))],
            "answer",
        );
        let features = [None, Some(FEATURES as i64)];
        Ok(self.network.finish(
            "together",
            &[("sound_features", &features), ("face_features", &features)],
            &[("answer", &[None, Some(2)])],
        ))
    }
}

/// Puts the network together from the weights its authors published.
pub fn build(weights: &HashMap<String, Weights>) -> Result<Parts, String> {
    let builder = || Builder {
        weights,
        network: Network::default(),
    };
    Ok(Parts {
        face: builder().face()?,
        sound: builder().sound()?,
        together: builder().together()?,
    })
}
