//! AutoCAD R11 and R12 drawings (`AC1009`).
//!
//! Releases before R13 store a drawing as fixed-size table records and
//! byte-aligned entity records; none of the bit-coded object layout of the
//! later versions applies. This module reads that layout
//! ([`read_drawing`]) and rebuilds the drawing as a
//! [`WriterDocument`](crate::writer::WriterDocument) ([`to_writer_document`]).
//! [`convert_to_r2000`] encodes it with the AC1015 writer, so that the rest
//! of the crate reads the drawing like any other R2000 file.
//!
//! What the conversion cannot carry over is counted in [`ConversionReport`].

mod convert;
pub mod model;
mod reader;

pub use convert::{convert_to_r2000, to_writer_document, ConversionReport};
pub use model::Drawing;
pub use reader::read_drawing;

/// Version tag of the drawings this module reads.
pub const VERSION_TAG: &str = "AC1009";

/// Whether `tag` (the first six bytes of a file) is a version this module reads.
pub fn is_supported_version(tag: &str) -> bool {
    tag == VERSION_TAG
}

#[cfg(test)]
mod tests;
