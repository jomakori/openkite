//! Search sheet: the Cmd/Ctrl-K surface that walks the console's navigation targets.
//!
//! The sheet is a thin shell over [`crate::palette`] — the same index the command palette
//! builds from projections — so matching, ranking and the `>` command escape are one
//! implementation, not two. What this module adds is the sheet's own shape: the four
//! scopes the sheet filters by (clusters, namespaces, workloads, applications), the
//! grouped result list with per-group counts, the active row the keyboard drives, and the
//! debounce boundary between what the user is typing and what the index is asked for.
//!
//! Targets are navigation destinations, not rows: the sheet renders in the shell chrome,
//! which has no access to any page's row set. A hit therefore carries its `href`, and
//! accepting a row navigates to it.

use std::collections::BTreeSet;

use crate::nav::{entry_path, CatalogueKind};
use crate::palette::{Entry as IndexEntry, Palette};

/// Quiet period after the last keystroke before the draft becomes the live query.
///
/// Typing is cheap once every keystroke only rewrites `draft`; the index is asked once, a
/// beat later, so a fast typist costs one query instead of one per character.
pub const DEBOUNCE_MS: u64 = 120;

/// Shown while the field is empty.
pub const EMPTY_QUERY: &str = "Type to search clusters, namespaces, workloads and applications.";

/// Shown when a query matches nothing.
pub const NO_MATCH: &str = "No row matches that search.";

/// The families the sheet groups results by; `All` is the unfiltered chip.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash, PartialOrd, Ord)]
pub enum Scope {
    /// Every family at once.
    #[default]
    All,
    /// The connected cluster and its nodes.
    Clusters,
    /// Namespaces.
    Namespaces,
    /// Pods, deployments and the rest of the workload kinds.
    Workloads,
    /// Argo CD applications.
    Applications,
}

impl Scope {
    /// Chips in the order the sheet renders them.
    pub const ALL: [Scope; 5] = [
        Scope::All,
        Scope::Clusters,
        Scope::Namespaces,
        Scope::Workloads,
        Scope::Applications,
    ];

    /// Stable key the view puts on a chip (`data-scope`).
    pub fn key(self) -> &'static str {
        match self {
            Scope::All => "all",
            Scope::Clusters => "clusters",
            Scope::Namespaces => "namespaces",
            Scope::Workloads => "workloads",
            Scope::Applications => "applications",
        }
    }

    /// Chip text and group heading.
    pub fn label(self) -> &'static str {
        match self {
            Scope::All => "All",
            Scope::Clusters => "Clusters",
            Scope::Namespaces => "Namespaces",
            Scope::Workloads => "Workloads",
            Scope::Applications => "Applications",
        }
    }

    /// Whether a cheap grouping of this scope is allowed through the filter.
    pub fn admits(self, scope: Scope) -> bool {
        self == Scope::All || self == scope
    }

    /// Parses a chip key back, for handlers that read it off the DOM.
    pub fn from_key(key: &str) -> Option<Scope> {
        Scope::ALL.into_iter().find(|scope| scope.key() == key)
    }
}

/// A key the sheet understands, so the view stays a dumb translator.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    /// Down arrow.
    Next,
    /// Up arrow.
    Prev,
    /// Home.
    First,
    /// End.
    Last,
    /// Enter: accepts the active row.
    Accept,
    /// Escape: closes.
    Close,
}

/// One navigation destination the sheet can reach.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Target {
    /// Family the target groups under.
    pub scope: Scope,
    /// Palette kind, e.g. `pods`.
    pub kind: String,
    /// Palette namespace; empty for cluster-scoped destinations.
    pub namespace: String,
    /// Text the index matches on.
    pub name: String,
    /// Bold line in the row.
    pub title: String,
    /// Dimmed line under the title.
    pub detail: String,
    /// Where accepting the row goes.
    pub href: String,
}

impl Target {
    /// Builds a target, keeping the display strings separate from the match key.
    pub fn new(
        scope: Scope,
        kind: &str,
        name: &str,
        title: &str,
        detail: &str,
        href: &str,
    ) -> Self {
        Self {
            scope,
            kind: kind.to_owned(),
            namespace: String::new(),
            name: name.to_owned(),
            title: title.to_owned(),
            detail: detail.to_owned(),
            href: href.to_owned(),
        }
    }

    /// Key the palette hit and this target agree on.
    fn key(&self) -> String {
        format!("{}/{}/{}", self.kind, self.namespace, self.name)
    }
}

/// Scope a catalogue kind belongs to; kinds outside the four families stay sidebar-only.
pub fn scope_for(kind: &CatalogueKind) -> Option<Scope> {
    match kind.key.as_ref() {
        "namespaces" => Some(Scope::Namespaces),
        "nodes" | "events" => Some(Scope::Clusters),
        "applications" | "argoapp" | "argoapps" => Some(Scope::Applications),
        _ => match kind.group {
            "Workloads" => Some(Scope::Workloads),
            "Cluster" => Some(Scope::Clusters),
            "Argo CD" => Some(Scope::Applications),
            _ => None,
        },
    }
}

/// Navigation targets for a shell: the connected cluster, then one per scoped kind.
pub fn targets(kinds: &[CatalogueKind], cluster: &str) -> Vec<Target> {
    let mut out = vec![Target::new(
        Scope::Clusters,
        "clusters",
        cluster,
        cluster,
        "cluster · nodes",
        &entry_path("Cluster", "nodes"),
    )];
    for kind in kinds {
        let Some(scope) = scope_for(kind) else {
            continue;
        };
        out.push(Target::new(
            scope,
            &kind.key,
            &kind.label,
            &kind.label,
            &format!("{} · {cluster}", kind.group),
            &entry_path(kind.group, &kind.key),
        ));
    }
    out
}

/// A result row, ready to render.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Row {
    /// Position in the flat result list; also the number in `id`.
    pub index: usize,
    /// Element id the input's `aria-activedescendant` points at.
    pub id: String,
    /// Family the row groups under.
    pub scope: Scope,
    /// Bold line.
    pub title: String,
    /// Dimmed line.
    pub detail: String,
    /// Navigation destination.
    pub href: String,
}

impl Row {
    fn new(index: usize, target: &Target) -> Self {
        Self {
            index,
            id: format!("sheet-row-{index}"),
            scope: target.scope,
            title: target.title.clone(),
            detail: target.detail.clone(),
            href: target.href.clone(),
        }
    }
}

/// One rendered group: heading, count, and its rows.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Group {
    /// Family this group stands for.
    pub scope: Scope,
    /// Heading text.
    pub label: &'static str,
    /// Rows in the group, which is what the heading counts.
    pub count: usize,
    /// The rows themselves, carrying their flat indices.
    pub rows: Vec<Row>,
}

/// One scope chip.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Chip {
    /// Scope the chip selects.
    pub scope: Scope,
    /// Chip text.
    pub label: &'static str,
    /// Whether this chip is the active filter.
    pub active: bool,
    /// Rows the current query would show under this scope.
    pub count: usize,
}

/// The sheet's state: what is typed, what was asked, which scope and which row is active.
#[derive(Clone, Debug)]
pub struct Sheet {
    open: bool,
    draft: String,
    query: String,
    scope: Scope,
    active: usize,
    targets: Vec<Target>,
    index: Palette,
}

impl Sheet {
    /// Builds a sheet over `targets`, closed and with an empty query.
    pub fn new(targets: Vec<Target>) -> Self {
        let index = Palette::build(targets.iter().map(|target| {
            IndexEntry::new(&target.kind, &target.namespace, &target.name)
                .with_labels(&[target.detail.as_str()])
        }));
        Self {
            open: false,
            draft: String::new(),
            query: String::new(),
            scope: Scope::All,
            active: 0,
            targets,
            index,
        }
    }

    /// Whether the sheet is showing; the view keys `aria-hidden` off this.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the sheet and focuses the first row.
    pub fn open(&mut self) {
        self.open = true;
        self.active = 0;
    }

    /// Closes the sheet, dropping the draft so a reopen starts clean.
    pub fn close(&mut self) {
        self.open = false;
        self.draft.clear();
        self.active = 0;
        self.scope = Scope::All;
        self.query.clear();
    }

    /// Opens a closed sheet and closes an open one.
    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open();
        }
    }

    /// What the input currently holds.
    pub fn draft(&self) -> &str {
        &self.draft
    }

    /// The query the index was last asked for.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Active scope filter.
    pub fn scope(&self) -> Scope {
        self.scope
    }

    /// Position of the active row in the flat list.
    pub fn active_index(&self) -> usize {
        self.active
    }

    /// Records a keystroke without querying. The debounce calls [`Self::commit_if`].
    pub fn type_query(&mut self, text: &str) {
        self.draft = text.to_owned();
        self.active = 0;
    }

    /// Commits the draft when it still holds `text`; a stale timer is a no-op.
    ///
    /// Returns whether the query moved, which is what the view uses to decide between
    /// re-rendering results and leaving them alone.
    pub fn commit_if(&mut self, text: &str) -> bool {
        if self.draft != text {
            return false;
        }
        let moved = self.query != text;
        self.query = text.to_owned();
        self.active = 0;
        moved
    }

    /// Commits whatever is in the field right now, debounce or not (Enter, chip clicks).
    pub fn commit(&mut self) -> bool {
        let draft = self.draft.clone();
        self.commit_if(&draft)
    }

    /// Applies a scope filter and rewinds the active row.
    pub fn set_scope(&mut self, scope: Scope) {
        self.scope = scope;
        self.active = 0;
    }

    /// Targets matching the query, before the scope filter.
    fn matching(&self) -> Vec<&Target> {
        let query = self.query.trim();
        if query.is_empty() {
            return self.targets.iter().collect();
        }
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut out = Vec::new();
        for key in self.index.query(query).iter().map(|hit| hit.key()) {
            if !seen.insert(key.clone()) {
                continue;
            }
            if let Some(target) = self.targets.iter().find(|target| target.key() == key) {
                out.push(target);
            }
        }
        out
    }

    /// The flat result list: query matches, scope filter applied, active row included.
    pub fn rows(&self) -> Vec<Row> {
        self.matching()
            .into_iter()
            .filter(|target| self.scope.admits(target.scope))
            .enumerate()
            .map(|(index, target)| Row::new(index, target))
            .collect()
    }

    /// Results bucketed into the groups the sheet renders, empty groups dropped.
    pub fn groups(&self) -> Vec<Group> {
        // Rank order interleaves families, so bucket by scope rather than grouping runs —
        // otherwise one family shows up twice with its rows split between the headings.
        let mut groups: Vec<Group> = Scope::ALL
            .into_iter()
            .map(|scope| Group {
                scope,
                label: scope.label(),
                count: 0,
                rows: Vec::new(),
            })
            .collect();
        for row in self.rows() {
            if let Some(group) = groups.iter_mut().find(|group| group.scope == row.scope) {
                group.count += 1;
                group.rows.push(row);
            }
        }
        groups.retain(|group| group.count > 0);
        groups
    }

    /// Chips with the row count each would show for the current query.
    pub fn chips(&self) -> Vec<Chip> {
        let matching = self.matching();
        Scope::ALL
            .into_iter()
            .map(|scope| Chip {
                scope,
                label: scope.label(),
                active: scope == self.scope,
                count: matching
                    .iter()
                    .filter(|target| scope.admits(target.scope))
                    .count(),
            })
            .collect()
    }

    /// The active row, or `None` when nothing matches.
    pub fn active_row(&self) -> Option<Row> {
        self.rows().get(self.active).cloned()
    }

    /// Id the input points `aria-activedescendant` at.
    pub fn active_id(&self) -> Option<String> {
        self.active_row().map(|row| row.id)
    }

    /// Moves the active row by `delta`, clamped to the list.
    pub fn move_by(&mut self, delta: isize) {
        let len = self.rows().len();
        if len == 0 {
            self.active = 0;
            return;
        }
        let moved = self.active as isize + delta;
        self.active = moved.clamp(0, len as isize - 1) as usize;
    }

    /// Moves to the first row.
    pub fn first(&mut self) {
        self.active = 0;
    }

    /// Moves to the last row.
    pub fn last(&mut self) {
        self.active = self.rows().len().saturating_sub(1);
    }

    /// Where Enter goes: the active row's target, if there is one.
    pub fn accept(&self) -> Option<String> {
        self.active_row().map(|row| row.href)
    }

    /// Applies one key. Returns the route to navigate to when the key accepts.
    ///
    /// `Accept` yields the active row's `href`; a sheet with no rows yields `None`, so a
    /// stray Enter on an empty result set goes nowhere instead of failing.
    pub fn press(&mut self, key: Key) -> Option<String> {
        match key {
            Key::Next => self.move_by(1),
            Key::Prev => self.move_by(-1),
            Key::First => self.first(),
            Key::Last => self.last(),
            // A closed dialog navigates nowhere: the keys only reach the sheet while it is
            // open, so refusing here is what keeps a stray handler from changing the route.
            Key::Accept => return if self.open { self.accept() } else { None },
            Key::Close => self.close(),
        }
        None
    }

    /// Empty-state line: a prompt when the field is empty, a miss message otherwise.
    pub fn empty_state(&self) -> Option<&'static str> {
        if !self.rows().is_empty() {
            return None;
        }
        if self.query.trim().is_empty() {
            Some(EMPTY_QUERY)
        } else {
            Some(NO_MATCH)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nav::CATALOGUE;

    fn sheet() -> Sheet {
        Sheet::new(targets(CATALOGUE, "prod-east"))
    }

    fn titles(sheet: &Sheet) -> Vec<String> {
        sheet.rows().into_iter().map(|row| row.title).collect()
    }

    #[test]
    fn the_closed_sheet_indexes_the_cluster_and_every_scoped_kind() {
        let sheet = sheet();
        assert!(!sheet.is_open());
        let rows = sheet.rows();
        assert!(rows.iter().any(|row| row.title == "prod-east"));
        for label in ["Namespaces", "Pods", "Deployments", "Nodes"] {
            assert!(
                rows.iter().any(|row| row.title == label),
                "missing {label} in {:?}",
                titles(&sheet)
            );
        }
    }

    #[test]
    fn opening_and_closing_toggles_the_visible_state() {
        let mut sheet = sheet();
        sheet.open();
        assert!(sheet.is_open());
        sheet.toggle();
        assert!(!sheet.is_open());
        sheet.toggle();
        assert!(sheet.is_open());
        sheet.close();
        assert!(!sheet.is_open());
    }

    #[test]
    fn a_stale_debounce_never_overwrites_a_newer_draft() {
        let mut sheet = sheet();
        sheet.type_query("po");
        assert_eq!(sheet.query(), "");
        assert!(sheet.commit_if("po"));
        assert_eq!(sheet.query(), "po");
        sheet.type_query("pods");
        assert!(!sheet.commit_if("po"), "a late timer must not fire");
        assert_eq!(sheet.query(), "po");
        assert!(sheet.commit());
        assert_eq!(sheet.query(), "pods");
    }

    #[test]
    fn a_query_narrows_the_rows_to_matches() {
        let mut sheet = sheet();
        sheet.type_query("pods");
        sheet.commit();
        let rows = sheet.rows();
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|row| row.scope == Scope::Workloads));
        assert_eq!(rows[0].title, "Pods");
        assert_eq!(rows[0].id, "sheet-row-0");
    }

    #[test]
    fn a_scope_filters_out_every_other_group() {
        let mut sheet = sheet();
        sheet.set_scope(Scope::Namespaces);
        let groups = sheet.groups();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].scope, Scope::Namespaces);
        assert_eq!(groups[0].count, groups[0].rows.len());
        assert!(sheet
            .rows()
            .iter()
            .all(|row| row.scope == Scope::Namespaces));
    }

    #[test]
    fn chips_count_what_each_scope_would_show() {
        let sheet = sheet();
        let chips = sheet.chips();
        assert_eq!(chips.len(), Scope::ALL.len());
        assert!(chips[0].active, "All is the resting chip");
        assert_eq!(chips[0].count, sheet.rows().len());
        assert!(chips
            .iter()
            .any(|chip| chip.scope == Scope::Namespaces && chip.count > 0));
    }

    #[test]
    fn every_group_is_listed_once_and_counts_its_rows() {
        let sheet = sheet();
        let groups = sheet.groups();
        let total: usize = groups.iter().map(|group| group.count).sum();
        assert_eq!(total, sheet.rows().len());
        let mut seen: Vec<Scope> = groups.iter().map(|group| group.scope).collect();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), groups.len());
    }

    #[test]
    fn arrow_keys_walk_the_rows_and_clamp_at_the_ends() {
        let mut sheet = sheet();
        sheet.open();
        let len = sheet.rows().len();
        assert!(len > 2);
        assert_eq!(sheet.active_id().as_deref(), Some("sheet-row-0"));
        sheet.move_by(1);
        assert_eq!(sheet.active_id().as_deref(), Some("sheet-row-1"));
        sheet.move_by(-1);
        sheet.move_by(-1);
        assert_eq!(sheet.active_index(), 0, "clamped at the top");
        sheet.last();
        assert_eq!(sheet.active_index(), len - 1);
        sheet.move_by(1);
        assert_eq!(sheet.active_index(), len - 1, "clamped at the bottom");
        sheet.first();
        assert_eq!(sheet.active_index(), 0);
    }

    #[test]
    fn enter_accepts_the_active_row_and_reports_its_route() {
        let mut sheet = sheet();
        sheet.open();
        sheet.type_query("pods");
        sheet.commit();
        let row = sheet.active_row().unwrap();
        assert_eq!(sheet.accept().as_deref(), Some(row.href.as_str()));
        assert_eq!(row.href, "/workloads/pods");
    }

    #[test]
    fn an_empty_field_prompts_and_a_miss_says_so() {
        let mut sheet = sheet();
        assert_eq!(sheet.empty_state(), None);
        sheet.type_query("zzzz-no-such-kind");
        sheet.commit();
        assert_eq!(sheet.rows().len(), 0);
        assert_eq!(sheet.empty_state(), Some(NO_MATCH));
        assert_eq!(sheet.accept(), None);

        let empty: Sheet = Sheet::new(Vec::new());
        assert_eq!(empty.empty_state(), Some(EMPTY_QUERY));
        assert_eq!(empty.chips()[0].count, 0);
    }

    #[test]
    fn keys_drive_the_sheet_through_one_entry_point() {
        let mut sheet = sheet();
        sheet.open();
        sheet.press(Key::Next);
        assert_eq!(sheet.active_index(), 1);
        sheet.press(Key::Prev);
        assert_eq!(sheet.active_index(), 0);
        sheet.press(Key::Last);
        assert_eq!(sheet.active_index(), sheet.rows().len() - 1);
        sheet.press(Key::First);
        let route = sheet.press(Key::Accept);
        assert_eq!(route.as_deref(), Some(sheet.rows()[0].href.as_str()));
        sheet.press(Key::Close);
        assert!(!sheet.is_open());
    }

    #[test]
    fn scope_keys_round_trip_for_dom_handlers() {
        for scope in Scope::ALL {
            assert_eq!(Scope::from_key(scope.key()), Some(scope));
        }
        assert_eq!(Scope::from_key("nope"), None);
    }
}
