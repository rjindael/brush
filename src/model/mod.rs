// SPDX-License-Identifier: GPL-3.0-or-later

// Several re-exports here are forward-looking API surface for later phases
// (Bgra/BlendMode for Phase 4 layers, DocPoint/doc_to_viewport for Phase 2/5
// rulers and tools) and aren't consumed yet.
#![allow(unused_imports, dead_code)]

mod color;
mod document;
mod geometry;
mod layer;
mod selection;

pub use color::Bgra;
pub use document::{Document, DocumentContent};
pub use geometry::{doc_to_viewport, nice_step, viewport_to_doc, DocPoint, Zoom};
pub use layer::{BlendMode, Layer};
pub use selection::Selection;
