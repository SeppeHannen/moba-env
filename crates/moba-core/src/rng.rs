use crate::sha256::sha256;

/// A key for one purpose (`domain`) in a game with `seed`: the first 8 bytes,
/// little-endian, of SHA-256 over the domain's bytes, a zero byte, and the seed
/// little-endian.
pub fn derive_seed(seed: u64, domain: &str) -> u64 {
    let mut message = domain.as_bytes().to_vec();
    message.push(0);
    message.extend_from_slice(&seed.to_le_bytes());
    let digest = sha256(&message);
    u64::from_le_bytes(std::array::from_fn(|i| digest[i]))
}

/// SplitMix64 pseudo-random generator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)` using the top 24 bits.
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u32 << 24) as f32
    }

    /// Uniform in `[lo, hi_exclusive)`. Returns `lo` when the range is empty.
    pub fn range_u32(&mut self, lo: u32, hi_exclusive: u32) -> u32 {
        if hi_exclusive <= lo {
            return lo;
        }
        lo + (self.next_u64() % u64::from(hi_exclusive - lo)) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rng_is_deterministic() {
        let (mut a, mut b) = (Rng::new(42), Rng::new(42));
        for _ in 0..1000 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
    }
    #[test]
    fn derive_seed_separates_domains() {
        let domains = [
            "moba/obs-id/blue",
            "moba/obs-id/red",
            "moba/ties",
            "moba/bot/0",
            "moba/bot/9",
        ];
        let keys: Vec<u64> = domains.iter().map(|d| derive_seed(1, d)).collect();
        for (i, a) in keys.iter().enumerate() {
            for (j, b) in keys.iter().enumerate() {
                assert_eq!(a == b, i == j, "{} and {}", domains[i], domains[j]);
            }
        }
        assert_eq!(derive_seed(1, "moba/ties"), derive_seed(1, "moba/ties"));
        assert_ne!(derive_seed(1, "moba/ties"), derive_seed(2, "moba/ties"));
    }
    #[test]
    fn derive_seed_known_answer() {
        // Python: int.from_bytes(hashlib.sha256(b"moba/ties\0" + (1).to_bytes(8, "little"))
        //     .digest()[:8], "little").
        assert_eq!(derive_seed(1, "moba/ties"), 0x95f4_4ea8_dd7b_ecc3);
    }
    #[test]
    fn splitmix64_known_answers() {
        // The reference SplitMix64 (Vigna's splitmix64.c), as Python computes it.
        let first3 = |seed| {
            let mut r = Rng::new(seed);
            [r.next_u64(), r.next_u64(), r.next_u64()]
        };
        assert_eq!(
            first3(0),
            [
                0xe220_a839_7b1d_cdaf,
                0x6e78_9e6a_a1b9_65f4,
                0x06c4_5d18_8009_454f
            ]
        );
        assert_eq!(
            first3(1),
            [
                0x910a_2dec_8902_5cc1,
                0xbeeb_8da1_658e_ec67,
                0xf893_a2ee_fb32_555e
            ]
        );
    }
    #[test]
    fn rng_f32_in_unit_interval() {
        let mut r = Rng::new(7);
        for _ in 0..10_000 {
            let x = r.next_f32();
            assert!((0.0..1.0).contains(&x));
        }
    }
}
