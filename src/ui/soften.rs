//! A frame blurred for Edit's preview, which has to be cheap enough for
//! every frame of a video.

use crate::services::playback::VideoFrame;

/// A frame blurred about as FFmpeg's gblur blurs it with `sigma` pixels:
/// made smaller by averaging, smoothed, and drawn large again by the
/// window.
pub fn soften(frame: &VideoFrame, sigma: f64) -> VideoFrame {
    let (width, height) = (frame.width as usize, frame.height as usize);
    let bytes = width * height * 4;
    if bytes == 0 || frame.rgba.len() < bytes {
        return frame.clone();
    }
    // Averaging k by k, smoothing three times by one and drawing it large
    // again spread a point by about 1.5 k.
    let k = (sigma / 1.5).round().max(1.0) as usize;
    let mut small = shrink(&frame.rgba[..bytes], width, k);
    let row = width.div_ceil(k) * 4;
    let mut spare = vec![0; small.len()];
    for _ in 0..3 {
        smooth_rows(&small, &mut spare, row);
        smooth_columns(&spare, &mut small, row);
    }
    VideoFrame {
        width: width.div_ceil(k) as u32,
        height: height.div_ceil(k) as u32,
        rgba: small,
    }
}

/// A picture made smaller: every `k` by `k` pixels averaged into one.
fn shrink(rgba: &[u8], width: usize, k: usize) -> Vec<u8> {
    if k == 1 {
        return rgba.to_vec();
    }
    let mut sums = vec![[0u32; 4]; width.div_ceil(k)];
    let row = sums.len() * 4;
    let mut small = Vec::with_capacity(rgba.len() / (width * 4 * k) * row + row);
    for lines in rgba.chunks(k * width * 4) {
        sums.fill([0; 4]);
        for line in lines.chunks_exact(width * 4) {
            for (square, sum) in line.chunks(k * 4).zip(&mut sums) {
                for pixel in square.as_chunks::<4>().0 {
                    for (sum, value) in sum.iter_mut().zip(pixel) {
                        *sum += u32::from(*value);
                    }
                }
            }
        }
        // Fewer where the picture ends.
        let high = lines.len() / (width * 4);
        for (at, sum) in sums.iter().enumerate() {
            let count = (high * k.min(width - at * k)) as u32;
            small.extend(sum.iter().map(|sum| (sum / count) as u8));
        }
    }
    small
}

/// Each pixel averaged with those beside it. The edges repeat.
fn smooth_rows(from: &[u8], to: &mut [u8], row: usize) {
    for (from, to) in from.chunks_exact(row).zip(to.chunks_exact_mut(row)) {
        let end = row - 4;
        let (first, last) = (&from[..4], &from[end..]);
        average([first, first, &from[4.min(end)..][..4]], &mut to[..4]);
        average(
            [&from[end.saturating_sub(4)..][..4], last, last],
            &mut to[end..],
        );
        if end > 4 {
            average(
                [&from[..end - 4], &from[4..end], &from[8..]],
                &mut to[4..end],
            );
        }
    }
}

/// Each pixel averaged with those above and below it. The edges repeat.
fn smooth_columns(from: &[u8], to: &mut [u8], row: usize) {
    let end = from.len() - row;
    for (at, to) in to.chunks_exact_mut(row).enumerate() {
        let at = at * row;
        let line = |at: usize| &from[at..at + row];
        average(
            [
                line(at.saturating_sub(row)),
                line(at),
                line((at + row).min(end)),
            ],
            to,
        );
    }
}

/// The rounded average of three values each. Dividing by three this way
/// takes 16 bits only, exact for every sum there is, so that the processor
/// does many at once.
fn average([a, b, c]: [&[u8]; 3], to: &mut [u8]) {
    for (to, ((a, b), c)) in to.iter_mut().zip(a.iter().zip(b).zip(c)) {
        let sum = (u16::from(*a) + u16::from(*b) + u16::from(*c) + 1) * 85;
        *to = ((sum + (sum >> 8) + 1) >> 8) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blurred_frame_is_smaller_and_smooth() {
        // Black and white columns, 64 by 36.
        let rgba = (0..36 * 64)
            .flat_map(|i| {
                let v = if i % 64 < 32 { 0 } else { 255 };
                [v, v, v, 255]
            })
            .collect();
        let frame = VideoFrame {
            width: 64,
            height: 36,
            rgba,
        };
        let soft = soften(&frame, 6.0);
        assert_eq!((soft.width, soft.height), (16, 9));
        let at = |x: usize| soft.rgba[(4 * 16 + x) * 4];
        // Dark far left, light far right, a ramp between, opaque.
        assert!(at(0) < 10 && at(15) > 245, "{} {}", at(0), at(15));
        assert!(at(7) > 40 && at(7) < 128 && at(8) > 128 && at(8) < 215);
        assert!(soft.rgba.chunks(4).all(|p| p[3] == 255));
        // A light blur keeps its size.
        assert_eq!(soften(&frame, 1.0).width, 64);
    }

    #[test]
    fn three_values_are_averaged_exactly() {
        for sum in 0..=255 * 3u16 {
            let (a, rest) = (sum.min(255), sum - sum.min(255));
            let (b, c) = (rest.min(255), rest - rest.min(255));
            let mut to = [0];
            average([&[a as u8], &[b as u8], &[c as u8]], &mut to);
            assert_eq!(u16::from(to[0]), (sum + 1) / 3, "{a} {b} {c}");
        }
    }

    /// What `soften` does, pixel by pixel.
    fn plainly(frame: &VideoFrame, k: usize) -> Vec<u8> {
        let (fw, fh) = (frame.width as usize, frame.height as usize);
        let (w, h) = (fw.div_ceil(k), fh.div_ceil(k));
        let mut now: Vec<u32> = Vec::new();
        for at in 0..w * h * 4 {
            let (x, y, c) = (at / 4 % w, at / 4 / w, at % 4);
            let square = (y * k..fh.min(y * k + k))
                .flat_map(|y| (x * k..fw.min(x * k + k)).map(move |x| (y * fw + x) * 4 + c))
                .map(|at| u32::from(frame.rgba[at]))
                .collect::<Vec<_>>();
            now.push(square.iter().sum::<u32>() / square.len() as u32);
        }
        for pass in 0..6 {
            now = (0..w * h * 4)
                .map(|at| {
                    let (x, y, c) = (at / 4 % w, at / 4 / w, at % 4);
                    let near = |step: usize, back: bool| match (pass % 2, back) {
                        (0, true) => (y, x.saturating_sub(step)),
                        (0, false) => (y, (x + step).min(w - 1)),
                        (_, true) => (y.saturating_sub(step), x),
                        (_, false) => ((y + step).min(h - 1), x),
                    };
                    let value = |(y, x): (usize, usize)| now[(y * w + x) * 4 + c];
                    (value(near(1, true)) + now[at] + value(near(1, false)) + 1) / 3
                })
                .collect();
        }
        now.into_iter().map(|v| v as u8).collect()
    }

    #[test]
    fn every_size_is_blurred_to_its_edges() {
        let mut seed = 1u32;
        for (width, height) in [(1, 1), (2, 1), (1, 2), (3, 3), (1, 9), (9, 1), (37, 21)] {
            let rgba = (0..width * height * 4)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8
                })
                .collect();
            let frame = VideoFrame {
                width,
                height,
                rgba,
            };
            for k in 1..=5 {
                let soft = soften(&frame, k as f64 * 1.5);
                assert_eq!(soft.rgba, plainly(&frame, k), "{width}x{height} by {k}");
                assert_eq!(soft.rgba.len() as u32, soft.width * soft.height * 4);
            }
        }
        // A frame that isn't all there stays as it is.
        let part = VideoFrame {
            width: 4,
            height: 4,
            rgba: vec![9; 12],
        };
        assert_eq!(soften(&part, 6.0).rgba, part.rgba);
    }
}
