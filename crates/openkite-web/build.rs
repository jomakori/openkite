//! Generates the hydration asset manifest `assets.rs` includes via
//! `include!(concat!(env!("OUT_DIR"), "/assets_manifest.rs"))`.
//!
//! When the `hydrate` feature is on and `OPENKITE_WEB_ASSETS` points at a
//! wasm-bindgen `--target web` output directory (openkite.js, the .wasm
//! bundle, and the `snippets/` tree those import), this walks it recursively
//! and bakes every file in via `include_bytes!`. The IBM Plex woff2 faces from
//! `crates/openkite-ui/assets/fonts` are always baked in under `fonts/`, so
//! the `/assets/fonts/...` URLs in the stylesheet resolve on every hydrate
//! build. An empty `OPENKITE_WEB_ASSETS` still leaves the font entries in
//! place; no other dist asset is baked without that directory.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=OPENKITE_WEB_ASSETS");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let manifest_path = out_dir.join("assets_manifest.rs");

    let hydrate = env::var("CARGO_FEATURE_HYDRATE").is_ok();
    let assets_dir = env::var("OPENKITE_WEB_ASSETS").ok();

    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let fonts_root = manifest_dir.join("../openkite-ui/assets/fonts");
    println!("cargo:rerun-if-changed={}", fonts_root.display());
    let mut entries = Vec::new();
    collect_files(&fonts_root, &fonts_root, &mut entries);
    for (relative, _) in &mut entries {
        *relative = format!("fonts/{relative}");
    }

    if let (true, Some(dir)) = (hydrate, assets_dir) {
        println!("cargo:rerun-if-changed={dir}");
        let root = PathBuf::from(&dir);
        collect_files(&root, &root, &mut entries);
    }
    entries.sort();

    let mut body = String::from("pub static ASSETS: &[(&str, &[u8])] = &[\n");
    for (relative, absolute) in &entries {
        body.push_str(&format!(
            "    ({relative:?}, include_bytes!({absolute:?})),\n"
        ));
    }
    body.push_str("];\n");
    let manifest = body;

    fs::write(&manifest_path, manifest).expect("write generated asset manifest");
}

/// Recursively collects every file under `dir`, recording it as a
/// (path-relative-to-`root`-with-forward-slashes, absolute-source-path) pair.
fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out);
        } else if path.is_file() {
            let relative = path
                .strip_prefix(root)
                .expect("walked file lives under root")
                .to_string_lossy()
                .replace('\\', "/");
            let absolute = fs::canonicalize(&path)
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned();
            out.push((relative, absolute));
        }
    }
}
