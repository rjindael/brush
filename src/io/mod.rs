// SPDX-License-Identifier: GPL-3.0-or-later

pub mod export;
pub mod native;

/// Wraps any displayable error as a plain `std::io::Error` - shared by
/// `native` and `export` so callers (`window.rs`) only need to handle one
/// error type regardless of whether the failure came from zip, serde_json,
/// cairo or gdk-pixbuf.
fn io_err(e: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::other(e.to_string())
}
