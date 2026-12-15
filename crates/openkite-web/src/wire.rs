//! Wire mirror of the shell chrome props: the page types in `openkite-ui`
//! (`CatalogueKind`, `Column`, ...) carry `&'static str`/`Cow<'static, str>`
//! fields that cannot round-trip through serde, so a hydration client needs a
//! small owned-string mirror instead. Keep this mirror to shell chrome only —
//! sidebar, nav, cluster/connection chrome — never the page body.
//!
//! `Connection` and `CatalogueKind` live in `openkite-ui`; Rust's orphan rules
//! block `impl From<...> for ...` / `impl TryFrom<...> for ...` between two
//! types that are both foreign to this crate (a `Connection` and a
//! `&str`/`String` both live outside `openkite-web`), so the conversions
//! below are plain functions rather than trait impls.

use std::borrow::Cow;
use std::collections::BTreeMap;

use openkite_ui::{CatalogueKind, Connection, Counts, CATALOGUE};

/// Serializable mirror of [`CatalogueKind`]: owned strings instead of
/// `Cow<'static, str>`/`&'static str`, so it round-trips through JSON.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct KindNav {
    pub key: String,
    pub label: String,
    pub group: String,
    pub icon: String,
}

/// Serializable mirror of the shell chrome inputs: everything `AppShell`
/// needs except the page body, which stays server-rendered HTML.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct ShellProps {
    pub counts: BTreeMap<String, u32>,
    pub kinds: Vec<KindNav>,
    pub active_path: String,
    pub cluster: String,
    pub connection: String,
}

/// Builds the wire kind list from the nav catalogue a page is rendering with.
pub fn kinds(nav: &[CatalogueKind]) -> Vec<KindNav> {
    nav.iter()
        .map(|kind| KindNav {
            key: kind.key.to_string(),
            label: kind.label.to_string(),
            group: kind.group.to_owned(),
            icon: kind.icon.to_owned(),
        })
        .collect()
}

/// Rebuilds `CatalogueKind`s from the wire list. `group`/`icon` stay
/// `&'static str` on `CatalogueKind`, so every row matches the curated
/// [`CATALOGUE`] by key; anything uncurated is dropped rather than rendered.
pub fn to_kinds(wire: &[KindNav]) -> Vec<CatalogueKind> {
    wire.iter()
        .filter_map(|kind| {
            let canonical = CATALOGUE
                .iter()
                .find(|candidate| candidate.key.as_ref() == kind.key.as_str())?;
            Some(CatalogueKind {
                key: canonical.key.clone(),
                label: Cow::Owned(kind.label.clone()),
                group: canonical.group,
                icon: canonical.icon,
            })
        })
        .collect()
}

/// Stable wire name for a connection state.
pub fn connection_label(connection: Connection) -> &'static str {
    match connection {
        Connection::Live => "live",
        Connection::Degraded => "degraded",
        Connection::Offline => "offline",
    }
}

/// Parses a connection wire label. A label the server never sends (a future
/// variant, or corrupt data) falls back to `Offline` — a shell that cannot
/// confirm the state should show disconnected, not claim a healthier one.
pub fn connection_from_label(label: &str) -> Connection {
    match label {
        "live" => Connection::Live,
        "degraded" => Connection::Degraded,
        _ => Connection::Offline,
    }
}

/// Owned-string mirror of [`Counts::as_map`].
pub fn counts_map(counts: &Counts) -> BTreeMap<String, u32> {
    counts
        .as_map()
        .iter()
        .map(|(kind, rows)| ((*kind).to_owned(), *rows as u32))
        .collect()
}

/// Looks up the `&'static str` behind a curated kind's key, so wire data
/// (which only has owned `String`s) can still populate [`Counts`], which
/// stores `&'static str` keys.
fn static_kind_key(key: &str) -> Option<&'static str> {
    CATALOGUE.iter().find_map(|candidate| {
        if candidate.key.as_ref() != key {
            return None;
        }
        match &candidate.key {
            Cow::Borrowed(static_key) => Some(*static_key),
            Cow::Owned(_) => None,
        }
    })
}

/// Rebuilds a chrome-only [`Counts`] from the wire map. Badge counts only
/// ever ask for curated kinds (`Counts::get` keys off `badge_kind`, which
/// only curated kinds set), so a kind without a curated match is dropped
/// rather than leaked into a `'static` string that doesn't exist.
pub fn to_counts(wire: &BTreeMap<String, u32>) -> Counts {
    wire.iter().fold(
        Counts::new(),
        |counts, (kind, rows)| match static_kind_key(kind) {
            Some(key) => counts.with(key, *rows as usize),
            None => counts,
        },
    )
}

/// `<script>` tag embedding this page's [`ShellProps`] as JSON, so a hydration
/// client can re-render the shell chrome without a second data fetch. The JSON
/// is escaped (`<` -> `<`) so a label or cluster name containing `</script>`
/// cannot break out of the tag. Empty when the `hydrate` feature is off, the
/// same way `assets::script_tag` stays empty, so default SSR builds never leak
/// a prop blob into the page.
#[cfg(feature = "hydrate")]
pub fn props_script(props: &ShellProps) -> String {
    let json = serde_json::to_string(props).expect("ShellProps always serializes");
    let escaped = json.replace('<', "\\u003c");
    format!("<script id=\"openkite-props\" type=\"application/json\">{escaped}</script>")
}

#[cfg(not(feature = "hydrate"))]
pub fn props_script(_props: &ShellProps) -> String {
    String::new()
}

/// Assembles [`ShellProps`] for one page render.
pub fn shell_props(
    counts: &Counts,
    nav_kinds: &[CatalogueKind],
    active_path: impl Into<String>,
    cluster: impl Into<String>,
    connection: Connection,
) -> ShellProps {
    ShellProps {
        counts: counts_map(counts),
        kinds: kinds(nav_kinds),
        active_path: active_path.into(),
        cluster: cluster.into(),
        connection: connection_label(connection).to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_round_trip_through_the_wire_type() {
        let wire_kinds = kinds(CATALOGUE);
        let restored = to_kinds(&wire_kinds);
        assert_eq!(restored, CATALOGUE.to_vec());
    }

    #[test]
    fn uncurated_wire_kinds_are_dropped() {
        let mut wire_kinds = kinds(CATALOGUE);
        wire_kinds.push(KindNav {
            key: "widgets".to_owned(),
            label: "Widgets".to_owned(),
            group: "Other".to_owned(),
            icon: "apps".to_owned(),
        });
        let restored = to_kinds(&wire_kinds);
        assert_eq!(restored, CATALOGUE.to_vec());
    }

    #[test]
    fn connection_labels_round_trip() {
        for connection in [Connection::Live, Connection::Degraded, Connection::Offline] {
            assert_eq!(
                connection_from_label(connection_label(connection)),
                connection
            );
        }
    }

    #[test]
    fn unknown_connection_label_falls_back_to_offline() {
        assert_eq!(
            connection_from_label("not-a-real-state"),
            Connection::Offline
        );
    }
}
