const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// FNV-1a 64-bit hasher over little-endian bytes, used to fingerprint game state.
#[derive(Clone, Debug)]
pub struct StateHasher {
    state: u64,
}

impl Default for StateHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl StateHasher {
    pub fn new() -> StateHasher {
        StateHasher { state: FNV_OFFSET }
    }

    pub(crate) fn bytes(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.state = (self.state ^ u64::from(*b)).wrapping_mul(FNV_PRIME);
        }
    }

    pub fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }

    pub fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }

    pub fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }

    pub fn bool(&mut self, v: bool) {
        self.bytes(&[v as u8]);
    }

    pub fn finish(&self) -> u64 {
        self.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hasher_sensitive_to_order_and_value() {
        let h = |v: &[u32]| {
            let mut s = StateHasher::new();
            for x in v {
                s.u32(*x);
            }
            s.finish()
        };
        assert_ne!(h(&[1, 2]), h(&[2, 1]));
        assert_eq!(h(&[1, 2]), h(&[1, 2]));
    }

    #[test]
    fn fnv1a_known_answers() {
        let fnv = |bytes: &[u8]| {
            let mut s = StateHasher::new();
            s.bytes(bytes);
            s.finish()
        };
        assert_eq!(fnv(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}
