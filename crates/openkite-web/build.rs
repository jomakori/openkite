//! Generates the hydration asset manifest `assets.rs` includes via
//! `include!(concat!(env!("OUT_DIR"), "/assets_manifest.rs"))`.
//!
//! When the `hydrate` feature is on and `OPENKITE_WEB_ASSETS` points at a
//! wasm-bindgen `--target web` output directory (openkite.js, the .wasm
//! bundle, and the `snippets/` tree those import), this walks it recursively
//! and bakes every file in via `include_bytes!`. Otherwise it emits an empty
//! manifest: a default (SSR-only) build, or a stray local `--features
//! hydrate` build with no assets dir set, never tries to serve a dist tree
//! that doesn't exist.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=OPENKITE_WEB_ASSETS");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let manifest_path = out_dir.join("assets_manifest.rs");

    let hydrate = env::var("CARGO_FEATURE_HYDRATE").is_ok();
    let assets_dir = env::var("OPENKITE_WEB_ASSETS").ok();

    let manifest = match (hydrate, assets_dir) {
        (true, Some(dir)) => {
            println!("cargo:rerun-if-changed={dir}");
            let root = PathBuf::from(&dir);
            let mut entries = Vec::new();
            collect_files(&root, &root, &mut entries);
            entries.sort();

            let mut body = String::from("pub static ASSETS: &[(&str, &[u8])] = &[\n");
            for (relative, absolute) in &entries {
                body.push_str(&format!(
                    "    ({relative:?}, include_bytes!({absolute:?})),\n"
                ));
            }
            body.push_str("];\n");
            body
        }
        _ => "pub static ASSETS: &[(&str, &[u8])] = &[];\n".to_owned(),
    };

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
