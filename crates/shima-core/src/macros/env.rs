use std::collections::HashMap;

/// Supplies macro values and randomness.
pub trait MacroEnv {
    /// Value of a no-argument macro such as `char`, `user` or `time`
    /// (name is lowercase). `None` leaves the macro as written.
    fn value(&mut self, name: &str) -> Option<String>;
    /// Uniform index in `0..len` (`len > 0`) for `{{random}}` and `{{roll}}`.
    fn random_index(&mut self, len: usize) -> usize;
    /// Index in `0..len` that is stable for a given `key` within one
    /// context (e.g. one message), for `{{pick}}`.
    fn pick_index(&mut self, len: usize, key: u64) -> usize;
}

/// A simple environment: a name→value map and a seeded PRNG.
/// The seed also stabilizes `{{pick}}`: use e.g. a hash of chat + message id.
#[derive(Debug, Clone)]
pub struct MapEnv {
    values: HashMap<String, String>,
    seed: u64,
    state: u64,
}

impl MapEnv {
    pub fn new(seed: u64) -> Self {
        Self { values: HashMap::new(), seed, state: splitmix(seed ^ 0x9e37_79b9_7f4a_7c15) }
    }

    #[must_use]
    pub fn with(mut self, name: &str, value: impl Into<String>) -> Self {
        self.set(name, value);
        self
    }

    pub fn set(&mut self, name: &str, value: impl Into<String>) {
        self.values.insert(name.to_lowercase(), value.into());
    }
}

fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

impl MacroEnv for MapEnv {
    fn value(&mut self, name: &str) -> Option<String> {
        self.values.get(name).cloned()
    }

    fn random_index(&mut self, len: usize) -> usize {
        self.state = splitmix(self.state);
        // The remainder is below `len`, so it fits back into usize.
        usize::try_from(self.state % len as u64).unwrap_or(0)
    }

    fn pick_index(&mut self, len: usize, key: u64) -> usize {
        usize::try_from(splitmix(self.seed ^ key) % len as u64).unwrap_or(0)
    }
}
