//! A plain `cargo build` of the extension module leaves Python's symbols undefined
//! (see `.cargo/config.toml`); on macOS the linker must be told they are resolved
//! when Python loads the module. maturin passes the same arguments itself.

fn main() {
    pyo3_build_config::add_extension_module_link_args();
}
