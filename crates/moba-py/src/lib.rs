//! `moba_env._core`: the moba-core engine as a Python extension module.

mod engine;
mod wire;

use pyo3::prelude::*;

#[pymodule]
mod _core {
    use pyo3::prelude::*;

    #[pymodule_export]
    use crate::engine::{Engine, bot_match_hash, canonical_command};

    #[pymodule_init]
    fn init(m: &Bound<'_, PyModule>) -> PyResult<()> {
        m.add("__version__", env!("CARGO_PKG_VERSION"))?;
        // `Engine`'s signature can only spell this as a literal; a test pins the two.
        m.add(
            "DEFAULT_MAX_GAME_SECS",
            moba_core::GameConfig::default().max_game_secs,
        )?;
        m.add("RULES_VERSION", moba_core::RULES_VERSION)?;
        m.add("TICKS_PER_SEC", moba_core::TICKS_PER_SEC)
    }
}
