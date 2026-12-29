/// Zero-dependency deterministic `SplitMix64` PRNG with fixed constants and shifts
/// (`rust-determinism-stack`, `INV-04`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// Fixed additive gamma constant.
    pub const INCREMENT: u64 = 0x9E37_79B9_7F4A_7C15;
    /// First Stafford Mix13 multiplier.
    pub const MUL_1: u64 = 0xBF58_476D_1CE4_E5B9;
    /// Second Stafford Mix13 multiplier.
    pub const MUL_2: u64 = 0x94D0_49BB_1331_11EB;

    /// Creates a new `SplitMix64` initialized with `seed`.
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Returns the raw internal state for snapshotting.
    #[must_use]
    pub const fn state(self) -> u64 {
        self.state
    }

    /// Mixes a 64-bit value statelessly using the fixed `SplitMix64` finalizer.
    #[must_use]
    pub const fn mix64(mut z: u64) -> u64 {
        z = (z ^ (z >> 30)).wrapping_mul(Self::MUL_1);
        z = (z ^ (z >> 27)).wrapping_mul(Self::MUL_2);
        z ^ (z >> 31)
    }

    /// Advances the generator and returns the next uniformly distributed `u64`.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(Self::INCREMENT);
        Self::mix64(self.state)
    }

    /// Returns a uniformly distributed value in `0..bound` using unbiased
    /// rejection sampling (Lemire-free modulo threshold, strictly `u64`).
    ///
    /// Returns `0` when `bound <= 1`.
    pub fn next_bounded_u64(&mut self, bound: u64) -> u64 {
        if bound <= 1 {
            return 0;
        }
        let threshold = bound.wrapping_neg() % bound;
        loop {
            let value = self.next_u64();
            if value >= threshold {
                return value % bound;
            }
        }
    }

    /// Performs an in-place Fisher-Yates shuffle using strictly `u64` indices and bounds.
    ///
    /// Callers implementing `SeededRandom` MUST sort `slice` by the canonical
    /// `Oldest-First` total-order key prior to calling this method.
    pub fn shuffle<T>(&mut self, slice: &mut [T]) {
        let mut i = slice.len() as u64;
        while i > 1 {
            let j = self.next_bounded_u64(i);
            i -= 1;
            slice.swap(i as usize, j as usize);
        }
    }
}
