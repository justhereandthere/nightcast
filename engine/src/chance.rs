//! Chance that can be had again: the same seed gives the same nights.

#[derive(Debug, Clone)]
pub struct Chance(u64);

impl Chance {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// SplitMix64, by Sebastiano Vigna.
    pub fn any(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// From 0 up to 1.
    pub fn part(&mut self) -> f64 {
        (self.any() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn below(&mut self, most: usize) -> usize {
        ((u128::from(self.any()) * most as u128) >> 64) as usize
    }

    /// Around 0, as a normal distribution of width 1 has it.
    pub fn bell(&mut self) -> f64 {
        let far = (-2.0 * (1.0 - self.part()).ln()).sqrt();
        far * (std::f64::consts::TAU * self.part()).cos()
    }

    pub fn shuffle<T>(&mut self, things: &mut [T]) {
        for at in (1..things.len()).rev() {
            things.swap(at, self.below(at + 1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_even_and_can_be_had_again() {
        let mut chance = Chance::new(7);
        let mut counts = [0; 10];
        for _ in 0..100_000 {
            counts[chance.below(10)] += 1;
        }
        assert!(counts.iter().all(|count| (9_600..10_400).contains(count)), "{counts:?}");
        let bells: Vec<f64> = (0..100_000).map(|_| chance.bell()).collect();
        let middle = bells.iter().sum::<f64>() / 1e5;
        let width = (bells.iter().map(|bell| (bell - middle).powi(2)).sum::<f64>() / 1e5).sqrt();
        assert!(middle.abs() < 0.02 && (width - 1.0).abs() < 0.02, "{middle} {width}");
        assert_eq!(Chance::new(7).any(), Chance::new(7).any());
    }
}
