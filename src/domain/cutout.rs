//! Cutting the streamer out of a webcam's picture, a person or a character:
//! which of the shapes the models see is the one, tidying it, and how large
//! the models work.

/// The longest side, in pixels, people are looked for at.
const LONGEST_SIDE: u32 = 640;
/// The longest side the one found is followed at in a clip that is saved. At
/// 256 98.7 % of the shape is the same, for half as much work again.
pub const SAVED_AT: u32 = 224;
/// And in a video that plays, where it has to be quick.
pub const PLAYED_AT: u32 = 192;
/// The longest side the model looks for people at; it then refines the edges
/// at the picture's own size. Larger is slower, and not better: at its full
/// size a webcam's microphone arm was taken for a part of the person.
const LOOKED_AT: f32 = 256.0;
/// A person covers at least this much of the picture.
const SMALLEST_PERSON: f32 = 0.01;
/// Another person is at least this large beside the largest one; anything
/// smaller is a piece of something else.
const ANOTHER_PERSON: f32 = 0.15;

/// The size a webcam of `width` by `height` pixels is looked at in, even on
/// both sides.
pub fn working_size(width: u32, height: u32) -> (u32, u32) {
    let longest = width.max(height).max(1);
    let scale = (LONGEST_SIDE as f32 / longest as f32).min(1.0);
    let even = |side: u32| (((side as f32 * scale) / 2.0).round() as u32 * 2).max(16);
    (even(width), even(height))
}

/// The size a webcam of `width` by `height` pixels is followed at, `longest`
/// on its longer side: the model divides it by 16.
pub fn following_size(width: u32, height: u32, longest: u32) -> (u32, u32) {
    let scale = longest as f32 / width.max(height).max(1) as f32;
    let side = |side: u32| ((side as f32 * scale / 16.0).round() as u32 * 16).max(48);
    (side(width), side(height))
}

/// Every how many frames the one followed is looked for; the mask moves from
/// one to the next in between.
pub fn every(frames_a_second: f64) -> u32 {
    ((frames_a_second / 15.0).round() as u32).max(1)
}

/// What the model is told to make its first, rough look smaller by.
pub fn look_ratio(width: u32, height: u32) -> f32 {
    (LOOKED_AT / width.max(height).max(1) as f32).min(1.0)
}

/// Whether there is anyone in the picture `mask` was made from.
pub fn someone(mask: &[f32]) -> bool {
    !mask.is_empty() && mask.iter().sum::<f32>() / mask.len() as f32 >= SMALLEST_PERSON
}

/// Part of a picture in pixels: left, top, right and bottom.
pub type Area = (usize, usize, usize, usize);

/// How likely a shape a model sees is the streamer whose webcam was drawn at
/// `webcam`: `logits` are over 0 inside it, `width` of them a row, and
/// `quality` is how well the model says it fits. `None`: too small. What is
/// behind a streamer reaches the webcam's sides and top, and goes on outside
/// it; the streamer stands free, though often not of the bottom.
pub fn likely(logits: &[f32], width: usize, quality: f32, webcam: Area) -> Option<f32> {
    let (left, top, right, bottom) = webcam;
    let (w, h) = (right.checked_sub(left)?, bottom.checked_sub(top)?);
    if w < 4 || h < 4 || right > width || bottom * width > logits.len() {
        return None;
    }
    let over = |least: f32| logits.iter().filter(|l| **l > least).count() as f32;
    let all = over(0.0);
    let size = (w * h) as f32;
    if all < 0.05 * size {
        return None;
    }
    let inside: Vec<bool> = (top..bottom)
        .flat_map(|y| &logits[y * width + left..y * width + right])
        .map(|l| *l > 0.0)
        .collect();
    let (_, sizes) = pieces(&inside, w);
    let within: usize = sizes.iter().sum();
    let largest = sizes.iter().copied().max().unwrap_or(0);
    if within == 0 {
        return None;
    }
    // The share of the side's pixels that are in the shape.
    let side = |x: usize| {
        let rows = (0..h).filter(|y| inside[y * w + x] || inside[y * w + x.max(1) - 1]);
        rows.count() as f32 / h as f32
    };
    let sides = (side(1) + side(w - 1)) / 2.0;
    let above = (0..w).filter(|x| inside[*x] || inside[w + x]).count() as f32 / w as f32;
    let sum: usize = (0..inside.len())
        .filter(|i| inside[*i])
        .map(|i| i % w)
        .sum();
    let middle = sum as f32 / within as f32 / w as f32;
    let off = (middle - 0.5).abs() * 2.0;
    let steady = over(1.0) / over(-1.0).max(1.0);
    let share = within as f32 / size;
    let usual = if (0.12..=0.65).contains(&share) {
        1.0
    } else {
        0.6
    };
    let joined = largest as f32 / within as f32;
    let contained = (within as f32 / all).powi(2);
    Some(
        quality
            * steady
            * contained
            * joined
            * (1.0 - sides)
            * (1.0 - above)
            * usual
            * (1.0 - 0.3 * off),
    )
}

/// Which of the shapes in one picture is the streamer: the likeliest, or the
/// one it is only a part of, such as a head without its hat. Each is how
/// likely it is and what is inside it.
pub fn whole(shapes: &[(f32, Vec<bool>)]) -> Option<usize> {
    let size = |shape: &[bool]| shape.iter().filter(|i| **i).count() as f32;
    let first = (0..shapes.len()).max_by(|a, b| shapes[*a].0.total_cmp(&shapes[*b].0))?;
    let (likeliest, most) = (shapes[first].0, 2.0 * size(&shapes[first].1));
    let mut order: Vec<usize> = (0..shapes.len()).collect();
    order.sort_by(|a, b| shapes[*b].0.total_cmp(&shapes[*a].0));
    let mut chosen = first;
    for other in order {
        let (likely, shape) = &shapes[other];
        let (now, new) = (size(&shapes[chosen].1), size(shape));
        let both = shape.iter().zip(&shapes[chosen].1);
        let both = both.filter(|(a, b)| **a && **b).count() as f32;
        if *likely >= 0.72 * likeliest && new > 1.02 * now && new < most && both >= 0.95 * now {
            chosen = other;
        }
    }
    Some(chosen)
}

/// What was seen in a webcam at one moment, as masks of the same size.
pub struct Moment {
    /// The likeliest shape, and how likely it is.
    pub shape: Option<(f32, Vec<bool>)>,
    /// Where a model that only knows people sees one.
    pub person: Vec<f32>,
}

/// A shape less likely than this is nobody.
const UNLIKELY: f32 = 0.35;

impl Moment {
    /// The person, when the shape is only a part of them, such as a shirt.
    fn more_of_a_person(&self, width: usize) -> Option<Vec<bool>> {
        let person: Vec<bool> = self.person.iter().map(|a| *a > 0.5).collect();
        let Some((_, shape)) = &self.shape else {
            return someone(&self.person).then_some(person);
        };
        let size = shape.iter().filter(|inside| **inside).count();
        // The piece of them the shape is in: there may be more people, in the
        // game behind a character.
        let (piece, sizes) = pieces(&person, width);
        let mut shared = vec![0usize; sizes.len()];
        for (number, inside) in piece.iter().zip(shape) {
            if *inside && *number != 0 {
                shared[*number as usize] += 1;
            }
        }
        let most = (0..sizes.len()).max_by_key(|number| shared[*number])?;
        let part = shared[most] as f32 >= 0.9 * size as f32;
        (part && sizes[most] as f32 > 1.2 * size as f32).then_some(person)
    }
}

/// Who is cut out of a webcam, seen at some moments: which moment shows them
/// best, and what is them in it.
pub fn choose(moments: &[&Moment], width: usize) -> Option<(usize, Vec<bool>)> {
    let people: Vec<(usize, Vec<bool>)> = (0..moments.len())
        .filter_map(|i| Some((i, moments[i].more_of_a_person(width)?)))
        .collect();
    // A character is taken for a person now and then.
    if !people.is_empty() && people.len() * 4 >= moments.len() * 3 {
        let sure = |i: usize| {
            let over = |least: f32| moments[i].person.iter().filter(|a| **a > least).count();
            over(0.9) as f32 / over(0.1).max(1) as f32
        };
        return people
            .into_iter()
            .max_by(|a, b| sure(a.0).total_cmp(&sure(b.0)));
    }
    let mut shapes: Vec<(usize, f32, Vec<bool>, usize)> = Vec::new();
    for (i, moment) in moments.iter().enumerate() {
        let Some((likely, shape)) = &moment.shape else {
            continue;
        };
        if *likely >= UNLIKELY {
            // Without what lies about, such as letters of the game.
            let (piece, sizes) = pieces(shape, width);
            let most = (1..sizes.len()).max_by_key(|number| sizes[*number])?;
            let shape = piece.iter().map(|number| *number as usize == most);
            shapes.push((i, *likely, shape.collect(), sizes[most]));
        }
    }
    // Streamers hardly change their size: where they are smaller than at
    // other moments a part of them, such as a hat, was not seen.
    let mut sizes: Vec<usize> = shapes.iter().map(|shape| shape.3).collect();
    sizes.sort_unstable_by(|a, b| b.cmp(a));
    let size = *sizes.get(1).or(sizes.first())? as f32;
    shapes.retain(|shape| shape.3 as f32 >= 0.96 * size);
    let best = shapes.into_iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
    Some((best.0, best.2))
}

/// `area` of `from`, which has `width` values a row, at another size. Between
/// its pixels it goes from one to the next.
pub fn resized(from: &[f32], width: usize, area: Area, to: (usize, usize)) -> Vec<f32> {
    let (left, top, right, bottom) = area;
    let line = |start: usize, end: usize, size: usize| -> Vec<(usize, usize, f32)> {
        let step = (end - start) as f32 / size as f32;
        (0..size)
            .map(|i| {
                let at = ((i as f32 + 0.5) * step - 0.5).clamp(0.0, (end - start - 1) as f32);
                let low = at as usize;
                (start + low, (start + low + 1).min(end - 1), at - low as f32)
            })
            .collect()
    };
    let columns = line(left, right, to.0);
    let mut sized = Vec::with_capacity(to.0 * to.1);
    for (y0, y1, down) in line(top, bottom, to.1) {
        for (x0, x1, across) in &columns {
            let row = |y: usize| {
                let (a, b) = (from[y * width + x0], from[y * width + x1]);
                a + (b - a) * across
            };
            let (a, b) = (row(y0), row(y1));
            sized.push(a + (b - a) * down);
        }
    }
    sized
}

/// How opaque a pixel is that the model gives `alpha`. The edge is drawn a
/// little inside the shape: round it the picture's own pixels are partly what
/// is behind the streamer, which would show as a rim.
pub fn edge(alpha: f32) -> f32 {
    let level = ((alpha - 0.55) / 0.4).clamp(0.0, 1.0);
    level * level * (3.0 - 2.0 * level)
}

/// A small grey picture, to see in what way someone moved.
#[derive(Clone, Default)]
pub struct Grey {
    values: Vec<f32>,
    width: usize,
    height: usize,
}

/// A [`Motion`] after which the pictures differ by more than this does not
/// explain them: who is seen turned round, say.
pub const FITS: f32 = 10.0;
/// From here on it will soon be so.
pub const FITS_WELL: f32 = 5.0;

/// The longer side of a [`Grey`], in pixels.
const GREY: usize = 96;

impl Grey {
    /// Of the `width` by `height` pixels of a picture with `N` bytes each
    /// that begin at `start`, its rows `row` bytes apart.
    pub fn of<const N: usize>(
        pixels: &[u8],
        start: usize,
        row: usize,
        (width, height): (usize, usize),
    ) -> Self {
        let longest = width.max(height).max(1);
        let side = |side: usize| (side * GREY / longest).max(8);
        let (w, h) = (side(width), side(height));
        let mut values = Vec::with_capacity(w * h);
        let span = |at: usize, of: usize, size: usize| {
            let from = at * size / of;
            from..((at + 1) * size / of).max(from + 1)
        };
        for y in 0..h {
            for x in 0..w {
                let (mut sum, mut count) = (0u32, 0u32);
                for sy in span(y, h, height) {
                    for sx in span(x, w, width) {
                        let at = start + sy * row + sx * N;
                        if let Some([r, g, b]) = pixels.get(at..at + 3) {
                            sum += 2 * u32::from(*r) + 5 * u32::from(*g) + u32::from(*b);
                            count += 8;
                        }
                    }
                }
                values.push(sum as f32 / count.max(1) as f32);
            }
        }
        Self {
            values,
            width: w,
            height: h,
        }
    }

    /// Where a mask of any size is sure of someone, for each of its pixels.
    pub fn inside(&self, sure: impl Fn(f32, f32) -> bool) -> Vec<bool> {
        let (w, h) = (self.width, self.height);
        let share = |at: usize, of: usize| (at as f32 + 0.5) / of as f32;
        (0..w * h)
            .map(|i| sure(share(i % w, w), share(i / w, h)))
            .collect()
    }

    fn half(&self) -> Self {
        let (width, height) = (self.width / 2, self.height / 2);
        let at = |x: usize, y: usize| self.values[y * self.width + x];
        let four =
            |x: usize, y: usize| (at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1)) / 4.0;
        Self {
            values: (0..width * height)
                .map(|i| four(i % width * 2, i / width * 2))
                .collect(),
            width,
            height,
        }
    }

    /// The value between pixels, and how it changes across and down.
    fn at(&self, x: f32, y: f32) -> Option<(f32, f32, f32)> {
        if !(x >= 0.0 && y >= 0.0) {
            return None;
        }
        let (left, top) = (x as usize, y as usize);
        if left + 1 >= self.width || top + 1 >= self.height {
            return None;
        }
        let (across, down) = (x - left as f32, y - top as f32);
        let i = top * self.width + left;
        let (a, b) = (self.values[i], self.values[i + 1]);
        let (c, d) = (self.values[i + self.width], self.values[i + self.width + 1]);
        let (upper, lower) = (a + (b - a) * across, c + (d - c) * across);
        Some((
            upper + (lower - upper) * down,
            (b - a) + ((d - c) - (b - a)) * down,
            lower - upper,
        ))
    }
}

/// How someone moved from one picture to another: how far each of their
/// points went across and down, by where it was from the picture's middle
/// (the first two numbers, for leaning, turning and growing) and at all (the
/// third). In shares of the picture's width.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Motion {
    across: [f32; 3],
    down: [f32; 3],
}

impl Motion {
    /// From `before` to `now`, as what is `inside` their shape in `before`
    /// shows it, and how different the two still are after it. `start` is a
    /// first guess, such as the motion to the picture before.
    pub fn between(before: &Grey, now: &Grey, inside: &[bool], start: Self) -> (Self, f32) {
        let same = (before.width, before.height) == (now.width, now.height);
        if !same || inside.len() != before.values.len() || before.width < 16 || before.height < 16 {
            return (Self::default(), f32::MAX);
        }
        let small = (before.half(), now.half());
        let small_inside: Vec<bool> = (0..small.0.values.len())
            .map(|i| {
                let (x, y) = (i % small.0.width * 2, i / small.0.width * 2);
                inside[y * before.width + x]
            })
            .collect();
        let none = Self::default();
        let mut best = (none, none.difference(before, now, inside));
        for start in [start, none] {
            let rough = start.closer(&small.0, &small.1, &small_inside);
            let found = rough.closer(before, now, inside);
            let off = found.difference(before, now, inside);
            if found.sound() && off < best.1 {
                best = (found, off);
            }
            if start == none || best.1 < FITS {
                break;
            }
        }
        best
    }

    fn sound(&self) -> bool {
        self.across.iter().chain(&self.down).all(|n| n.abs() < 0.5)
    }

    /// Where a pixel of the picture before is now.
    fn now(&self, x: f32, y: f32, width: f32, height: f32) -> (f32, f32) {
        let (dx, dy) = (x - width / 2.0, y - height / 2.0);
        let went = |by: [f32; 3]| by[0] * dx + by[1] * dy + by[2] * width;
        (x + went(self.across), y + went(self.down))
    }

    /// Where a pixel of the picture now was before.
    pub fn before(&self, x: f32, y: f32, width: f32, height: f32) -> (f32, f32) {
        let dx = x - width / 2.0 - self.across[2] * width;
        let dy = y - height / 2.0 - self.down[2] * width;
        let (a, b) = (1.0 + self.across[0], self.across[1]);
        let (c, d) = (self.down[0], 1.0 + self.down[1]);
        let size = a * d - b * c;
        (
            width / 2.0 + (d * dx - b * dy) / size,
            height / 2.0 + (a * dy - c * dx) / size,
        )
    }

    /// `mask`, `width` pixels a row, after this.
    pub fn moved(&self, mask: &[f32], width: usize) -> Vec<f32> {
        let height = mask.len() / width.max(1);
        if *self == Self::default() || width < 2 || height < 2 {
            return mask.to_vec();
        }
        let (w, h) = (width as f32, height as f32);
        let mut moved = Vec::with_capacity(mask.len());
        for y in 0..height {
            for x in 0..width {
                let (u, v) = self.before(x as f32, y as f32, w, h);
                // What came in from beyond the sides goes on as at them.
                let (u, v) = (u.clamp(0.0, w - 1.001), v.clamp(0.0, h - 1.001));
                let (i, j) = (u as usize, v as usize);
                let (across, down) = (u - i as f32, v - j as f32);
                let at = j * width + i;
                let upper = mask[at] + (mask[at + 1] - mask[at]) * across;
                let (a, b) = (mask[at + width], mask[at + width + 1]);
                moved.push(upper + (a + (b - a) * across - upper) * down);
            }
        }
        moved
    }

    /// How different the two pictures still are, at most 40 for each pixel:
    /// a mouth that opens says nothing about where its head went.
    fn difference(&self, before: &Grey, now: &Grey, inside: &[bool]) -> f32 {
        let (w, h) = (before.width as f32, before.height as f32);
        let (mut sum, mut count) = (0.0, 0.0);
        for i in (0..inside.len()).filter(|i| inside[*i]) {
            let (x, y) = ((i % before.width) as f32, (i / before.width) as f32);
            let (x, y) = self.now(x, y, w, h);
            if let Some((value, _, _)) = now.at(x, y) {
                sum += (value - before.values[i]).abs().min(40.0);
                count += 1.0;
            }
        }
        if count == 0.0 {
            f32::MAX
        } else {
            sum / count
        }
    }

    /// Lucas and Kanade's way: where the picture changes across its edges
    /// tells how far they went.
    fn closer(mut self, before: &Grey, now: &Grey, inside: &[bool]) -> Self {
        let (w, h) = (before.width as f32, before.height as f32);
        for _ in 0..8 {
            let mut sums = [[0f64; 7]; 6];
            for i in (0..inside.len()).filter(|i| inside[*i]) {
                let (x, y) = ((i % before.width) as f32, (i / before.width) as f32);
                let (to_x, to_y) = self.now(x, y, w, h);
                let Some((value, across, down)) = now.at(to_x, to_y) else {
                    continue;
                };
                let off = before.values[i] - value;
                let trust = if off.abs() <= 12.0 {
                    1.0
                } else {
                    12.0 / off.abs()
                };
                let (dx, dy) = (x / w - 0.5, (y - h / 2.0) / w);
                let change = [
                    across * w * dx,
                    across * w * dy,
                    across * w,
                    down * w * dx,
                    down * w * dy,
                    down * w,
                ];
                for (row, a) in sums.iter_mut().zip(change) {
                    for (sum, b) in row.iter_mut().zip(change) {
                        *sum += f64::from(trust * a * b);
                    }
                    row[6] += f64::from(trust * a * off);
                }
            }
            let Some(step) = solved(sums) else {
                break;
            };
            for (way, step) in self.across.iter_mut().chain(&mut self.down).zip(step) {
                *way += step;
            }
            if step.iter().all(|step| step.abs() < 2e-4) {
                break;
            }
        }
        self
    }
}

/// Six equations with six unknowns.
fn solved(mut rows: [[f64; 7]; 6]) -> Option<[f32; 6]> {
    for i in 0..6 {
        let most = (i..6).max_by(|a, b| rows[*a][i].abs().total_cmp(&rows[*b][i].abs()))?;
        rows.swap(i, most);
        let first = rows[i];
        if first[i].abs() < 1e-6 {
            return None;
        }
        for (at, row) in rows.iter_mut().enumerate() {
            if at != i {
                let share = row[i] / first[i];
                for (value, first) in row.iter_mut().zip(first) {
                    *value -= share * first;
                }
            }
        }
    }
    Some(std::array::from_fn(|i| (rows[i][6] / rows[i][i]) as f32))
}

/// Takes what isn't a person out of a mask of `width` pixels a row: loose
/// pieces, and the faint remains of thin things in front of or behind the
/// person, such as a microphone's arm. What the model is sure of stays, so
/// fingers do.
pub fn tidy(mask: &mut [f32], width: usize) {
    if width == 0 || mask.len() < width {
        return;
    }
    let height = mask.len() / width;
    let people = largest(mask.iter().map(|a| *a > 0.5).collect(), width);
    if !people.contains(&true) {
        mask.fill(0.0);
        return;
    }
    // The body without its thin parts: what is further than `thin` from
    // anything outside it, and everything about as close to that.
    let thin = (width.max(height) as f32 * 0.013).max(1.5);
    let outside: Vec<bool> = people.iter().map(|inside| !inside).collect();
    let deep = distances(&outside, width);
    let core: Vec<bool> = deep.iter().map(|d| *d > thin).collect();
    let near = match core.contains(&true) {
        true => distances(&core, width),
        // Nothing but thin parts.
        false => vec![0.0; mask.len()],
    };
    let person = distances(&people, width);
    for (i, alpha) in mask.iter_mut().enumerate() {
        // 0 at the body, 1 well away from it.
        let away = ((near[i] - 1.5 * thin) / thin).clamp(0.0, 1.0);
        // Hair and edges are partly see-through; far from the body only what
        // is nearly certain is kept.
        let floor = 0.1 + 0.5 * away;
        let level = ((*alpha - floor) / (0.92 - floor)).clamp(0.0, 1.0);
        // What isn't joined to a person fades out a little way from one.
        let joined = (1.0 - (person[i] - thin) / thin).clamp(0.0, 1.0);
        *alpha = level * joined;
    }
}

/// `shape` with only its largest piece, and those nearly as large.
fn largest(shape: Vec<bool>, width: usize) -> Vec<bool> {
    let (piece, sizes) = pieces(&shape, width);
    let enough = sizes.iter().copied().max().unwrap_or(0) as f32 * ANOTHER_PERSON;
    piece
        .iter()
        .map(|number| *number != 0 && sizes[*number as usize] as f32 >= enough)
        .collect()
}

/// The number of the piece each pixel of `shape` is in, 0 outside it, and how
/// large each piece is.
fn pieces(shape: &[bool], width: usize) -> (Vec<u32>, Vec<usize>) {
    let height = shape.len() / width;
    let mut piece = vec![0u32; shape.len()];
    let mut sizes = vec![0usize];
    let mut next = Vec::new();
    for start in 0..shape.len() {
        if !shape[start] || piece[start] != 0 {
            continue;
        }
        let number = sizes.len() as u32;
        let mut size = 0;
        piece[start] = number;
        next.push(start);
        while let Some(at) = next.pop() {
            size += 1;
            let (x, y) = (at % width, at / width);
            let mut reach = |to: usize| {
                if shape[to] && piece[to] == 0 {
                    piece[to] = number;
                    next.push(to);
                }
            };
            if x > 0 {
                reach(at - 1);
            }
            if x + 1 < width {
                reach(at + 1);
            }
            if y > 0 {
                reach(at - width);
            }
            if y + 1 < height {
                reach(at + width);
            }
        }
        sizes.push(size);
    }
    (piece, sizes)
}

/// How far each pixel is from the nearest one in `shape`, about. The
/// picture's edge is not outside anything: a person goes on beyond it.
fn distances(shape: &[bool], width: usize) -> Vec<f32> {
    const FAR: f32 = 1e6;
    const ACROSS: f32 = std::f32::consts::SQRT_2;
    let height = shape.len() / width;
    let mut d: Vec<f32> = shape
        .iter()
        .map(|inside| if *inside { 0.0 } else { FAR })
        .collect();
    for y in 0..height {
        for x in 0..width {
            let at = y * width + x;
            let mut best = d[at];
            if x > 0 {
                best = best.min(d[at - 1] + 1.0);
            }
            if y > 0 {
                best = best.min(d[at - width] + 1.0);
                if x > 0 {
                    best = best.min(d[at - width - 1] + ACROSS);
                }
                if x + 1 < width {
                    best = best.min(d[at - width + 1] + ACROSS);
                }
            }
            d[at] = best;
        }
    }
    for y in (0..height).rev() {
        for x in (0..width).rev() {
            let at = y * width + x;
            let mut best = d[at];
            if x + 1 < width {
                best = best.min(d[at + 1] + 1.0);
            }
            if y + 1 < height {
                best = best.min(d[at + width] + 1.0);
                if x + 1 < width {
                    best = best.min(d[at + width + 1] + ACROSS);
                }
                if x > 0 {
                    best = best.min(d[at + width - 1] + ACROSS);
                }
            }
            d[at] = best;
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 200;
    const H: usize = 120;

    /// A mask with `alpha` in each box: left, top, right, bottom.
    fn mask(boxes: &[([usize; 4], f32)]) -> Vec<f32> {
        let mut mask = vec![0.0; W * H];
        for ([l, t, r, b], alpha) in boxes {
            for y in *t..*b {
                for x in *l..*r {
                    mask[y * W + x] = *alpha;
                }
            }
        }
        mask
    }

    const BODY: ([usize; 4], f32) = ([80, 30, 150, 120], 1.0);

    #[test]
    fn a_person_stays_whole_to_the_edge_of_the_picture() {
        let mut tidied = mask(&[BODY]);
        tidy(&mut tidied, W);
        assert_eq!(tidied, mask(&[BODY]));
    }

    #[test]
    fn loose_pieces_and_a_faint_arm_go_while_sure_fingers_stay() {
        let loose = ([10, 10, 20, 20], 0.9);
        let arm = ([30, 80, 80, 84], 0.55);
        let finger = ([150, 60, 170, 64], 1.0);
        let mut tidied = mask(&[BODY, loose, arm, finger]);
        tidy(&mut tidied, W);
        assert_eq!(tidied[15 * W + 15], 0.0, "a loose piece");
        assert_eq!(tidied[82 * W + 40], 0.0, "the arm");
        assert_eq!(tidied[62 * W + 168], 1.0, "a finger");
        assert_eq!(tidied[60 * W + 100], 1.0, "the body");
    }

    #[test]
    fn two_people_both_stay() {
        let other = ([10, 40, 50, 120], 1.0);
        let mut tidied = mask(&[BODY, other]);
        tidy(&mut tidied, W);
        assert_eq!(tidied, mask(&[BODY, other]));
    }

    #[test]
    fn an_empty_picture_stays_empty() {
        let mut nobody = mask(&[([0, 0, W, H], 0.3)]);
        tidy(&mut nobody, W);
        assert!(nobody.iter().all(|a| *a == 0.0));
        assert!(!someone(&nobody));
        assert!(!someone(&[]));
        assert!(someone(&mask(&[BODY])));
        tidy(&mut [], 0);
    }

    #[test]
    fn large_webcams_are_looked_at_smaller() {
        assert_eq!(working_size(396, 264), (396, 264));
        assert_eq!(working_size(1920, 1080), (640, 360));
        assert_eq!(working_size(3, 1), (16, 16));
        assert_eq!(look_ratio(200, 100), 1.0);
        assert!((look_ratio(640, 360) - 0.4).abs() < 1e-6);
    }

    const CAM: Area = (20, 20, 180, 120);

    fn logits(boxes: &[[usize; 4]]) -> Vec<f32> {
        let mut seen = vec![-8.0; W * H];
        for [l, t, r, b] in boxes {
            for y in *t..*b {
                for x in *l..*r {
                    seen[y * W + x] = 8.0;
                }
            }
        }
        seen
    }

    #[test]
    fn who_stands_free_in_the_webcam_is_likelier_than_what_is_behind() {
        let rate = |boxes: &[[usize; 4]]| likely(&logits(boxes), W, 0.9, CAM);
        let character = rate(&[[70, 40, 130, 120]]).unwrap();
        assert!(character > 0.8, "{character}");
        // The room, the picture all round, and something in a corner.
        assert!(rate(&[[20, 20, 180, 70]]).unwrap() < 0.2);
        assert!(rate(&[[0, 0, W, H]]).unwrap() < 0.1);
        assert!(rate(&[[20, 60, 60, 120]]).unwrap() < character / 1.3);
        assert_eq!(rate(&[[70, 40, 80, 50]]), None, "too small");
        assert_eq!(rate(&[[0, 0, 19, 100]]), None, "not in the webcam");
        assert_eq!(likely(&[], W, 0.9, CAM), None);
        assert_eq!(likely(&logits(&[]), W, 0.9, (5, 5, 5, 5)), None);
    }

    fn shape(boxes: &[[usize; 4]]) -> Vec<bool> {
        logits(boxes).iter().map(|l| *l > 0.0).collect()
    }

    const HEAD: [usize; 4] = [80, 50, 140, 120];
    const HAT: [usize; 4] = [80, 30, 140, 50];

    #[test]
    fn a_character_keeps_its_hat() {
        let bare = (0.9, shape(&[HEAD]));
        let dressed = (0.8, shape(&[HEAD, HAT]));
        let room = (0.2, shape(&[[20, 20, 180, 120]]));
        let hat = (0.85, shape(&[HAT]));
        assert_eq!(whole(&[bare.clone(), room, dressed, hat]), Some(2));
        assert_eq!(whole(&[bare]), Some(0));
        assert_eq!(whole(&[]), None);
    }

    fn moment(likely: f32, shape_: &[[usize; 4]], person: &[[usize; 4]]) -> Moment {
        Moment {
            shape: (!shape_.is_empty()).then(|| (likely, shape(shape_))),
            person: logits(person).iter().map(|l| f32::from(*l > 0.0)).collect(),
        }
    }

    fn chosen(moments: &[Moment]) -> Option<(usize, Vec<bool>)> {
        choose(&moments.iter().collect::<Vec<_>>(), W)
    }

    #[test]
    fn a_person_is_more_than_their_shirt_and_a_character_is_no_person() {
        const SHIRT: [usize; 4] = [70, 80, 150, 120];
        let whole_person = [SHIRT, [90, 30, 130, 80]];
        let seen = [moment(0.5, &[SHIRT], &whole_person)];
        assert_eq!(chosen(&seen), Some((0, shape(&whole_person))));
        // Only in the people's model.
        let seen = [moment(0.0, &[], &whole_person)];
        assert_eq!(chosen(&seen), Some((0, shape(&whole_person))));

        // Someone in the game beside the character.
        let hero = [10, 20, 60, 120];
        let seen = [
            moment(0.7, &[HEAD], &[]),
            moment(0.8, &[HEAD, HAT], &[HEAD, hero]),
        ];
        assert_eq!(chosen(&seen), Some((1, shape(&[HEAD, HAT]))));
        // Taken for a part of a person once.
        let seen = [
            moment(0.8, &[HEAD], &[]),
            moment(0.7, &[HEAD], &[[60, 10, 180, 120]]),
        ];
        assert_eq!(chosen(&seen), Some((0, shape(&[HEAD]))));

        // Once without the hat, though that looks likelier; and with
        // something lying about.
        let lying = [20, 100, 30, 110];
        let seen = [
            moment(0.8, &[HEAD], &[]),
            moment(0.6, &[HEAD, HAT, lying], &[]),
            moment(0.5, &[HEAD, HAT], &[]),
        ];
        assert_eq!(chosen(&seen), Some((1, shape(&[HEAD, HAT]))));

        assert_eq!(chosen(&[moment(0.2, &[HEAD], &[])]), None);
        assert_eq!(chosen(&[]), None);
    }

    #[test]
    fn masks_change_size() {
        assert_eq!(
            resized(&[0.0, 1.0], 2, (0, 0, 2, 1), (4, 1)),
            [0.0, 0.25, 0.75, 1.0]
        );
        assert_eq!(
            resized(&[0.0, 1.0, 2.0, 3.0], 2, (1, 0, 2, 2), (1, 2)),
            [1.0, 3.0]
        );
        assert_eq!(following_size(370, 362, 256), (256, 256));
        assert_eq!(following_size(396, 264, PLAYED_AT), (192, 128));
        assert_eq!(following_size(1000, 10, SAVED_AT), (224, 48));
        for (rate, looks) in [
            (60.0, 4),
            (59.94, 4),
            (30.0, 2),
            (24.0, 2),
            (50.0, 3),
            (10.0, 1),
        ] {
            assert_eq!(every(rate), looks, "{rate}");
        }
    }

    #[test]
    fn the_edge_is_drawn_inside_the_shape() {
        assert_eq!(edge(0.0), 0.0);
        assert_eq!(edge(0.5), 0.0);
        assert!(edge(0.75) > 0.4 && edge(0.75) < 0.6);
        assert_eq!(edge(1.0), 1.0);
    }

    /// A spotted streamer before a game that went elsewhere.
    fn spotted(motion: Motion, game: f32) -> Grey {
        let (width, height) = (96usize, 96usize);
        let values = (0..width * height).map(|i| {
            let (x, y) = ((i % width) as f32, (i / width) as f32);
            let (u, v) = motion.before(x, y, width as f32, height as f32);
            let inside = (u - 48.0).hypot(v - 52.0) < 30.0;
            let (a, b) = if inside { (u, v) } else { (x + game, y * 2.0) };
            128.0 + 60.0 * (a * 0.31).sin() * (b * 0.27).cos()
        });
        Grey {
            values: values.collect(),
            width,
            height,
        }
    }

    #[test]
    fn it_is_seen_how_someone_leans_and_goes() {
        let before = spotted(Motion::default(), 0.0);
        let inside: Vec<bool> = (0..96 * 96)
            .map(|i| ((i % 96) as f32 - 48.0).hypot((i / 96) as f32 - 52.0) < 29.0)
            .collect();
        for (grown, turned, across, down) in [
            (0.0, 0.0, 0.0, 0.0),
            (0.0, 0.05, 0.03, -0.02),
            (0.04, -0.06, -0.03, 0.01),
        ] {
            let moved = Motion {
                across: [grown, -turned, across],
                down: [turned, grown, down],
            };
            let now = spotted(moved, 11.0);
            let (found, off) = Motion::between(&before, &now, &inside, Motion::default());
            assert!(off < FITS, "{off}");
            for (x, y) in [(30.0, 30.0), (60.0, 70.0)] {
                let (a, b) = (
                    moved.before(x, y, 96.0, 96.0),
                    found.before(x, y, 96.0, 96.0),
                );
                let off = (a.0 - b.0).hypot(a.1 - b.1);
                assert!(off < 0.6, "{moved:?} as {found:?}: {off} off");
            }
        }
        let nobody = vec![false; 96 * 96];
        let none = Motion::between(&before, &before, &nobody, Motion::default());
        assert_eq!(none.0, Motion::default());
        let other = Grey::default();
        let none = Motion::between(&before, &other, &inside, Motion::default());
        assert_eq!(none, (Motion::default(), f32::MAX));
    }

    #[test]
    fn a_mask_moves_with_who_it_is_of() {
        let motion = Motion {
            across: [0.0, 0.0, 0.1],
            ..Motion::default()
        };
        let moved = motion.moved(&mask(&[BODY]), W);
        assert_eq!(moved[60 * W + 95], 0.0);
        assert_eq!(moved[60 * W + 165], 1.0);
        assert_eq!(moved[119 * W + 120], 1.0, "to the bottom");
        assert_eq!(Motion::default().moved(&mask(&[BODY]), W), mask(&[BODY]));
    }

    #[test]
    fn a_small_grey_picture_is_made_of_a_part() {
        let mut rgba = vec![0u8; 200 * 100 * 4];
        for y in 0..100 {
            for x in 100..200 {
                rgba[(y * 200 + x) * 4..][..3].fill(200);
            }
        }
        let right = Grey::of::<4>(&rgba, 100 * 4, 200 * 4, (100, 100));
        assert_eq!((right.width, right.height), (96, 96));
        assert!(right.values.iter().all(|value| *value == 200.0));
    }
}
