//! Parity gate: the design contract, the shipped stylesheet and the shipped markup
//! have to name the same surfaces.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The contract this gate enforces.
const CONTRACT: &str = "docs/design-surfaces.md";

/// Shipped contract classes the console names somewhere in its crate sources,
/// measured when the add-tab menu row landed (132 of 165). The floor only goes
/// up: closing a gap means raising it in the same change.
const MARKUP_FLOOR: usize = 132;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crate sits under crates/")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// Cells of every `| a | b |` line in `doc`, trimmed.
fn rows(doc: &str) -> Vec<Vec<String>> {
    doc.lines()
        .filter(|line| line.starts_with('|'))
        .map(|line| {
            line.trim()
                .trim_matches('|')
                .split('|')
                .map(|cell| cell.trim().to_string())
                .collect()
        })
        .collect()
}

/// Class names a contract cell names; `.chip.active` names `chip`.
fn classes(cell: &str) -> Vec<String> {
    cell.split_whitespace()
        .filter_map(|token| token.strip_prefix('.'))
        .map(|token| token.split('.').next().unwrap_or(token))
        .filter(|name| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
        .map(str::to_string)
        .collect()
}

/// True when `hay` mentions `name` as a whole selector or identifier.
fn mentions(hay: &str, name: &str) -> bool {
    let boundary = |c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let mut from = 0;
    while let Some(at) = hay[from..].find(name) {
        let start = from + at;
        let end = start + name.len();
        let before = hay[..start].chars().next_back();
        let after = hay[end..].chars().next();
        if before.is_none_or(boundary) && after.is_none_or(boundary) {
            return true;
        }
        from = end;
    }
    false
}

/// Drops `/* … */` blocks: rules name classes, comments describe history.
fn without_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(open) = rest.find("/*") {
        out.push_str(&rest[..open]);
        match rest[open..].find("*/") {
            Some(close) => rest = &rest[open + close + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// The stylesheet as selector text: dots become separators so `mentions` matches
/// whole names, compound selectors included, and never a dotted property value.
fn selectors() -> String {
    without_comments(&read("crates/openkite-ui/assets/console.css")).replace('.', " ")
}

/// Every `.rs` file under `crates/*/src`, concatenated.
fn sources() -> String {
    fn walk(dir: &Path, out: &mut String) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push_str(&fs::read_to_string(&path).unwrap_or_default());
                out.push('\n');
            }
        }
    }

    let mut out = String::new();
    let mut crate_sources: Vec<PathBuf> = fs::read_dir(root().join("crates"))
        .expect("crates/ exists")
        .flatten()
        .map(|entry| entry.path().join("src"))
        .filter(|path| path.is_dir())
        .collect();
    crate_sources.sort();
    for src in crate_sources {
        walk(&src, &mut out);
    }
    out
}

/// Class values the markup declares: quoted strings on `class:` / `class="…"` lines.
///
/// Only class values count here. Ids, module names and unrelated identifiers stay out,
/// so the retired check flags a returning selector rather than a returning word.
fn class_values(sources: &str) -> String {
    let mut out = String::new();
    for line in sources.lines() {
        if !(line.contains("class:") || line.contains("class=\"")) {
            continue;
        }
        for value in line.split('"').skip(1).step_by(2) {
            out.push_str(value);
            out.push(' ');
        }
    }
    out
}

/// The frozen mockup's stylesheet and markup, concatenated.
fn mockup() -> String {
    let dir = root().join("docs/reference/opendesign-console");
    let mut out = String::new();
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .expect("mockup directory exists")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("css" | "html")
            )
        })
        .collect();
    paths.sort();
    for path in paths {
        out.push_str(&fs::read_to_string(path).unwrap_or_default());
        out.push('\n');
    }
    out
}

/// Contract classes on rows whose status starts with `shipped`.
fn shipped_classes(rows: &[Vec<String>]) -> BTreeSet<String> {
    rows.iter()
        .filter(|row| row.len() >= 5 && row[0].parse::<usize>().is_ok())
        .filter(|row| row[4].starts_with("shipped"))
        .flat_map(|row| classes(&row[2]))
        .collect()
}

/// Every class the surface table names, shipped or deferred.
fn contract_classes(rows: &[Vec<String>]) -> BTreeSet<String> {
    rows.iter()
        .filter(|row| row.len() >= 5 && row[0].parse::<usize>().is_ok())
        .flat_map(|row| classes(&row[2]))
        .collect()
}

#[test]
fn contract_classes_are_shipped() {
    let doc = read(CONTRACT);
    let rows = rows(&doc);
    let contract = contract_classes(&rows);
    let shipped = shipped_classes(&rows);
    assert!(
        contract.len() >= 100 && shipped.len() >= 80,
        "contract table unreadable: {} classes, {} shipped",
        contract.len(),
        shipped.len()
    );

    let css = selectors();
    let markup = sources();
    let mockup = mockup();

    let styled: Vec<&String> = shipped
        .iter()
        .filter(|name| mentions(&css, name.as_str()))
        .collect();
    let emitted: Vec<&String> = shipped
        .iter()
        .filter(|name| mentions(&markup, name.as_str()))
        .collect();
    let drawn: Vec<&String> = contract
        .iter()
        .filter(|name| mentions(&mockup, name.as_str()))
        .collect();

    let unstyled: Vec<&String> = shipped
        .iter()
        .filter(|name| !mentions(&css, name.as_str()))
        .collect();
    let unemitted: Vec<&String> = shipped
        .iter()
        .filter(|name| !mentions(&markup, name.as_str()))
        .collect();

    assert!(
        unstyled.is_empty(),
        "contract names {} shipped classes the stylesheet does not style: {:?}",
        unstyled.len(),
        unstyled
    );

    let summary = format!(
        "parity: contract {} classes, mockup draws {}/{}, console styles {}/{}, console emits {}/{} ({:.1}%)",
        contract.len(),
        drawn.len(),
        contract.len(),
        styled.len(),
        shipped.len(),
        emitted.len(),
        shipped.len(),
        100.0 * emitted.len() as f64 / shipped.len() as f64
    );
    println!("{summary}");
    if !unemitted.is_empty() {
        println!(
            "parity: styled but not emitted yet ({}): {:?}",
            unemitted.len(),
            unemitted
        );
    }

    assert!(
        emitted.len() >= MARKUP_FLOOR,
        "{summary} — below the {} class floor. Raise the floor when you close a gap, never lower it.",
        MARKUP_FLOOR
    );
}

#[test]
fn retired_names_stay_retired() {
    let doc = read(CONTRACT);
    let rows = rows(&doc);
    let retired: BTreeSet<String> = rows
        .iter()
        .filter(|row| row.len() == 2 && row[0].starts_with('.'))
        .flat_map(|row| classes(&row[0]))
        .collect();
    assert!(
        retired.len() >= 20,
        "retired table unreadable: {} names",
        retired.len()
    );

    let css = selectors();
    let markup = class_values(&sources());
    let back: Vec<&String> = retired
        .iter()
        .filter(|name| mentions(&css, name.as_str()) || mentions(&markup, name.as_str()))
        .collect();
    assert!(
        back.is_empty(),
        "retired vocabulary came back: {:?} — the shipped selector beside it in {CONTRACT} is the replacement",
        back
    );
}
