//! Chance for the tests that try anything.

/// The same throws every time for the same number.
pub struct Dice(u64);

impl Dice {
    /// `number` counts the tries.
    pub fn new(number: u64) -> Self {
        Self(number.wrapping_mul(0x9E37_79B9_7F4A_7C15).max(1))
    }

    fn throw(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11
    }

    pub fn below(&mut self, sides: usize) -> usize {
        (self.throw() % sides.max(1) as u64) as usize
    }

    pub fn one_in(&mut self, sides: usize) -> bool {
        self.below(sides) == 0
    }

    pub fn between(&mut self, from: f64, to: f64) -> f64 {
        let share = self.throw() as f64 / (1u64 << 53) as f64;
        from + (to - from) * share
    }

    pub fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }

    /// One of `ids`; now and then one that isn't there.
    pub fn id(&mut self, ids: &[u32]) -> u32 {
        match ids.is_empty() || self.one_in(20) {
            true => 9_999,
            false => self.of(ids),
        }
    }

    /// A time around a video of `total` seconds, sometimes far off it.
    pub fn time(&mut self, total: f64) -> f64 {
        match self.below(12) {
            0 => 0.0,
            1 => total,
            2 => self.between(-30.0, 0.0),
            3 => self.between(total, total + 60.0),
            _ => self.between(0.0, total),
        }
    }

    /// By how much something is dragged: a little, or a lot.
    pub fn pull(&mut self) -> f64 {
        let most = self.of(&[0.05, 0.5, 5.0, 40.0]);
        self.between(-most, most)
    }
}
