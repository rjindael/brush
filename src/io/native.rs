// SPDX-License-Identifier: GPL-3.0-or-later

//! Brush's native project file format (`.brush`): a ZIP container with a
//! JSON manifest plus one lossless PNG per layer. Preserves every layer's
//! pixels, opacity, blend mode, visibility, lock state and order exactly -
//! unlike flattened raster/SVG export (see `io::export`), a `.brush` file
//! is meant to be reopened and kept editing, not shared or viewed
//! elsewhere.
//!
//! Undo/redo history is deliberately *not* persisted. `history::Command` is
//! a plain trait object with no serialization support (only one concrete
//! implementor exists today, but the trait itself has no `Serialize`
//! bound), and layer-list operations (add/remove/reorder) already aren't
//! part of undo/redo history in memory either - see
//! `DocumentContent::add_layer`'s docs. Teaching the format to round-trip
//! history would mean solving that gap too, for a feature few raster
//! editors' native formats actually offer. Reopening a `.brush` file
//! starts with a fresh, empty history stack, same as opening a flattened
//! image.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::{BlendMode, Document, Layer};

use super::io_err;

const FORMAT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct LayerManifest {
    name: String,
    opacity: f64,
    blend_mode: BlendMode,
    visible: bool,
    locked: bool,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    format_version: u32,
    width: i32,
    height: i32,
    active_layer: usize,
    layers: Vec<LayerManifest>,
}

pub fn save(document: &Document, path: &Path) -> std::io::Result<()> {
    let manifest = Manifest {
        format_version: FORMAT_VERSION,
        width: document.width,
        height: document.height,
        active_layer: document.active_layer,
        layers: document
            .layers
            .iter()
            .map(|layer| LayerManifest {
                name: layer.name.clone(),
                opacity: layer.opacity,
                blend_mode: layer.blend_mode,
                visible: layer.visible,
                locked: layer.locked,
            })
            .collect(),
    };
    let manifest_json = serde_json::to_vec_pretty(&manifest).map_err(io_err)?;

    let file = File::create(path)?;
    let mut zip = zip::ZipWriter::new(file);

    zip.start_file(
        "manifest.json",
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
    )
    .map_err(io_err)?;
    zip.write_all(&manifest_json)?;

    // Stored, not Deflated: PNG bytes are already compressed, so a second
    // deflate pass just burns CPU for negligible size savings.
    let layer_options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (i, layer) in document.layers.iter().enumerate() {
        let mut png_bytes: Vec<u8> = Vec::new();
        layer.surface.write_to_png(&mut png_bytes).map_err(io_err)?;
        zip.start_file(format!("layers/{i}.png"), layer_options).map_err(io_err)?;
        zip.write_all(&png_bytes)?;
    }

    zip.finish().map_err(io_err)?;
    Ok(())
}

pub fn load(path: &Path) -> std::io::Result<Document> {
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file).map_err(io_err)?;

    let manifest: Manifest = {
        let mut entry = archive.by_name("manifest.json").map_err(io_err)?;
        let mut json = String::new();
        entry.read_to_string(&mut json)?;
        serde_json::from_str(&json).map_err(io_err)?
    };

    let mut layers = Vec::with_capacity(manifest.layers.len());
    for (i, layer_manifest) in manifest.layers.iter().enumerate() {
        let mut bytes = Vec::new();
        {
            let mut entry = archive.by_name(&format!("layers/{i}.png")).map_err(io_err)?;
            entry.read_to_end(&mut bytes)?;
        }
        let surface = cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(bytes)).map_err(io_err)?;
        let mut layer = Layer::from_surface(layer_manifest.name.clone(), surface);
        layer.opacity = layer_manifest.opacity;
        layer.blend_mode = layer_manifest.blend_mode;
        layer.visible = layer_manifest.visible;
        layer.locked = layer_manifest.locked;
        layers.push(layer);
    }
    if layers.is_empty() {
        return Err(io_err("Brush project file has no layers"));
    }

    let layer_count = layers.len();
    let mut document = Document::from_layers(manifest.width, manifest.height, layers);
    document.active_layer = manifest.active_layer.min(layer_count - 1);
    document.file_path = Some(path.to_path_buf());
    Ok(document)
}
