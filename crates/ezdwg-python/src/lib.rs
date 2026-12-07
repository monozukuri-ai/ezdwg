use pyo3::prelude::*;

mod api;
mod atomic_write;

pub use ezdwg_core::{
    bit, container, core, dwg, embedded_text, entities, io, objects, pre_r13, writer,
};

/// A Python module implemented in Rust. The name of this function must match
/// the `lib.name` setting in the `Cargo.toml`, else Python will not be able to
/// import the module.
#[pymodule]
fn _core(m: &Bound<'_, PyModule>) -> PyResult<()> {
    api::register(m)
}
