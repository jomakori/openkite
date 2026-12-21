//! Search sheet: the Cmd/Ctrl-K surface that walks the console's navigation targets.
//!
//! The sheet is a thin shell over [`crate::palette`] — the same index the command palette
//! builds from projections — so matching, ranking and the `>` command escape are one
//! implementation, not two. What this module adds is the sheet's own shape: the five
//! scopes the mockup chips carry (all, menu, resources, clusters, actions), the grouped
//! result list, the active row the keyboard drives, and the debounce boundary between what
//! the user is typing and what the index is asked for.
//!
//! Targets are the shell's own destinations — the sidebar's nav tree, the rows the current
//! page payload already holds, the connected cluster and the quick actions with a handler —
//! so the sheet can reach a page the payload never mentions. A hit carries its `href`, and
//! accepting a row navigates to it, except for an action, whose `href` is [`RELOAD`] and
//! whose handler the shell runs instead.

use std::collections::BTreeSet;

use crate::nav::{entry_path, NavGroup};
use crate::palette::{Entry as IndexEntry, Palette};

/// Quiet period after the last keystroke before the draft becomes the live query.
///
/// Typing is cheap once every keystroke only rewrites `draft`; the index is asked once, a
/// beat later, so a fast typist costs one query instead of one per character.
pub const DEBOUNCE_MS: u64 = 120;

/// Shown while the field is empty.
pub const EMPTY_QUERY: &str = "Type to search pages, resources, clusters and actions.";

/// Shown when a query matches nothing.
pub const NO_MATCH: &str = "No row matches that search.";

/// Heading over the action rows an empty field lists.
pub const QUICK_ACTIONS: &str = "Quick actions";

/// Heading over the navigation rows an empty field lists.
pub const JUMP_TO: &str = "Jump to";

/// `href` of the refresh action; the shell runs a reload for it instead of navigating.
pub const RELOAD: &str = "action:refresh";

/// The families the sheet groups results by; `All` is the unfiltered chip.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash, PartialOrd, Ord)]
pub enum Scope {
    /// Every family at once.
    #[default]
    All,
    /// Every entry in the sidebar's nav tree.
    Menu,
    /// Rows the current page payload holds.
    Resources,
    /// The connected cluster.
    Clusters,
    /// Quick actions that have a handler.
    Actions,
}

impl Scope {
    /// Chips in the order the sheet renders them.
    pub const ALL: [Scope; 5] = [
        Scope::All,
        Scope::Menu,
        Scope::Resources,
        Scope::Clusters,
        Scope::Actions,
    ];

    /// Stable key the view puts on a chip (`data-scope`).
    pub fn key(self) -> &'static str {
        match self {
            Scope::All => "all",
            Scope::Menu => "menu",
            Scope::Resources => "res",
            Scope::Clusters => "cluster",
            Scope::Actions => "action",
        }
    }

    /// Chip text and group heading.
    pub fn label(self) -> &'static str {
        match self {
            Scope::All => "All",
            Scope::Menu => "Menu",
            Scope::Resources => "Resources",
            Scope::Clusters => "Clusters",
            Scope::Actions => "Actions",
        }
    }

    /// Whether a grouping of this scope is allowed through the filter.
    pub fn admits(self, scope: Scope) -> bool {
        self == Scope::All || self == scope
    }

    /// The next chip, wrapping; `back` is Shift-Tab.
    pub fn cycle(self, back: bool) -> Scope {
        let at = Scope::ALL
            .iter()
            .position(|scope| *scope == self)
            .unwrap_or_default();
        let len = Scope::ALL.len();
        let next = if back {
            (at + len - 1) % len
        } else {
            (at + 1) % len
        };
        Scope::ALL[next]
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

/// One row the current page payload already holds, projected into the Resources scope.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Resource {
    /// Kind label, e.g. `Pods`.
    pub kind: String,
    /// Namespace the row lives in; empty for cluster-scoped rows.
    pub namespace: String,
    /// Text the index matches on.
    pub name: String,
    /// Page the row was rendered on; accepting the row returns there.
    pub href: String,
}

impl Resource {
    /// Builds one resource row from the payload.
    pub fn new(kind: &str, namespace: &str, name: &str, href: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            namespace: namespace.to_owned(),
            name: name.to_owned(),
            href: href.to_owned(),
        }
    }
}

/// Menu targets: every enabled entry in the nav tree, in sidebar order.
pub fn menu_targets(groups: &[NavGroup], cluster: &str) -> Vec<Target> {
    let mut out = Vec::new();
    for group in groups {
        for entry in group.entries.iter().filter(|entry| entry.enabled) {
            let detail = match entry.badge_kind {
                Some(_) => format!("{} · {cluster}", group.title),
                None => group.title.to_owned(),
            };
            // The path is a match label as well, so `pvc` reaches `/storage/pvcs`.
            out.push(Target::new(
                Scope::Menu,
                &entry.path,
                &entry.label,
                &entry.label,
                &detail,
                &entry.path,
            ));
        }
    }
    out
}

/// Action targets: the quick actions this console can actually run.
pub fn action_targets() -> Vec<Target> {
    vec![Target::new(
        Scope::Actions,
        "action-refresh",
        "Refresh resources",
        "Refresh resources",
        "Action",
        RELOAD,
    )]
}

/// Everything the sheet can reach: the nav tree, the page's rows, the cluster, the actions.
pub fn targets(groups: &[NavGroup], resources: &[Resource], cluster: &str) -> Vec<Target> {
    let mut out = menu_targets(groups, cluster);
    out.extend(resources.iter().map(|resource| {
        let detail = if resource.namespace.is_empty() {
            resource.kind.clone()
        } else {
            format!("{} · {}", resource.kind, resource.namespace)
        };
        let mut target = Target::new(
            Scope::Resources,
            &resource.kind,
            &resource.name,
            &resource.name,
            &detail,
            &resource.href,
        );
        target.namespace = resource.namespace.clone();
        target
    }));
    out.push(Target::new(
        Scope::Clusters,
        "clusters",
        cluster,
        cluster,
        "cluster · nodes",
        &entry_path("Cluster", "nodes"),
    ));
    out.extend(action_targets());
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
    /// Object namespace, empty for rows that name no object.
    pub namespace: String,
    /// Object name, which is the row's `title` for a resource.
    pub name: String,
    /// Navigation destination, or [`RELOAD`] for an action.
    pub href: String,
}

/// What activating a row asks the shell to do.
///
/// A resource row names an object, so it has to reach the table that shows it: the route
/// alone would open the page with nothing selected.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Act {
    /// Open the inspector on the row discussing `namespace`/`name`, which lives at `href`.
    Inspect {
        /// Page holding the table the object is listed in.
        href: String,
        /// Object namespace, empty for a cluster-scoped object.
        namespace: String,
        /// Object name as the table lists it.
        name: String,
    },
    /// Navigate to the row's destination.
    Navigate {
        /// Route to assign.
        href: String,
    },
    /// Re-read the cluster instead of navigating.
    Reload,
}

impl Row {
    fn new(index: usize, target: &Target) -> Self {
        Self {
            index,
            id: format!("sheet-row-{index}"),
            scope: target.scope,
            title: target.title.clone(),
            detail: target.detail.clone(),
            namespace: target.namespace.clone(),
            name: target.name.clone(),
            href: target.href.clone(),
        }
    }

    /// What accepting this row means: a route, a reload, or an object to select.
    pub fn act(&self) -> Act {
        if self.href == RELOAD {
            Act::Reload
        } else if self.scope == Scope::Resources {
            Act::Inspect {
                href: self.href.clone(),
                namespace: self.namespace.clone(),
                name: self.name.clone(),
            }
        } else {
            Act::Navigate {
                href: self.href.clone(),
            }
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
                .with_labels(&[target.detail.as_str(), target.href.as_str()])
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

    /// Empties the field and reruns the query as empty, staying open on the same scope.
    ///
    /// The field's X is a clear, not a close: the sheet has to stay up and the view
    /// refocuses the input after this so the next keystroke lands in the field.
    pub fn clear_query(&mut self) {
        self.draft.clear();
        self.query.clear();
        self.active = 0;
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

    /// Scopes the current field shows, in render order.
    ///
    /// An empty field with the All chip is the mockup's resting state: quick actions on
    /// top, pages under them, and no resource or cluster rows to scroll past.
    fn visible_scopes(&self) -> Vec<Scope> {
        if self.query.trim().is_empty() && self.scope == Scope::All {
            return vec![Scope::Actions, Scope::Menu];
        }
        Scope::ALL
            .into_iter()
            .filter(|scope| *scope != Scope::All && self.scope.admits(*scope))
            .collect()
    }

    /// Heading for a group: the mockup's resting titles, otherwise the family name.
    fn heading(&self, scope: Scope) -> &'static str {
        if self.query.trim().is_empty() && self.scope == Scope::All {
            match scope {
                Scope::Actions => QUICK_ACTIONS,
                _ => JUMP_TO,
            }
        } else {
            scope.label()
        }
    }

    /// The flat result list: query matches, scope filter applied, in render order.
    pub fn rows(&self) -> Vec<Row> {
        let matching = self.matching();
        let cap = self.cap();
        let mut out: Vec<Row> = Vec::new();
        for scope in self.visible_scopes() {
            for target in matching
                .iter()
                .filter(|target| target.scope == scope)
                .take(cap)
            {
                out.push(Row::new(out.len(), target));
            }
        }
        out
    }

    /// Rows one family may show: the mockup keeps the all-scope view short and lets a
    /// single scope run long.
    fn cap(&self) -> usize {
        if self.scope == Scope::All {
            5
        } else {
            40
        }
    }

    /// Results bucketed into the groups the sheet renders, empty groups dropped.
    pub fn groups(&self) -> Vec<Group> {
        let rows = self.rows();
        let mut out = Vec::new();
        for scope in self.visible_scopes() {
            let bucket: Vec<Row> = rows
                .iter()
                .filter(|row| row.scope == scope)
                .cloned()
                .collect();
            if bucket.is_empty() {
                continue;
            }
            out.push(Group {
                scope,
                label: self.heading(scope),
                count: bucket.len(),
                rows: bucket,
            });
        }
        out
    }

    /// The five chips, in mockup order, one pressed.
    pub fn chips(&self) -> Vec<Chip> {
        Scope::ALL
            .into_iter()
            .map(|scope| Chip {
                scope,
                label: scope.label(),
                active: scope == self.scope,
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

    /// Where Enter goes: the active row, if there is one, with its object identity.
    pub fn accept(&self) -> Option<Row> {
        self.active_row()
    }

    /// Applies one key. Returns the row Enter accepted, if any.
    ///
    /// `Accept` yields the active row, whose [`Row::act`] says what to do with it; a sheet
    /// with no rows yields `None`, so a stray Enter on an empty result set goes nowhere.
    pub fn press(&mut self, key: Key) -> Option<Row> {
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
    use crate::nav::{build_nav, CATALOGUE, VIEWS};

    /// The nav tree the shell builds for the curated catalogue.
    fn nav() -> Vec<NavGroup> {
        build_nav(CATALOGUE, VIEWS)
    }

    /// A sheet over the real nav tree, with no page rows.
    fn sheet() -> Sheet {
        Sheet::new(targets(&nav(), &[], "prod-east"))
    }

    /// A sheet with one committed query.
    fn searched(query: &str) -> Sheet {
        let mut sheet = sheet();
        sheet.type_query(query);
        sheet.commit_if(query);
        sheet
    }

    fn titles(sheet: &Sheet) -> Vec<String> {
        sheet.rows().into_iter().map(|row| row.title).collect()
    }

    /// Number of enabled nav entries the shell's tree carries.
    fn nav_rows() -> usize {
        nav()
            .iter()
            .flat_map(|group| group.entries.iter())
            .filter(|entry| entry.enabled)
            .count()
    }

    #[test]
    fn the_sheet_indexes_every_enabled_nav_entry() {
        // Kinds the payload-only index missed: every one is a sidebar destination.
        for query in ["configmap", "service", "secret", "pvc"] {
            assert!(
                !searched(query).rows().is_empty(),
                "`{query}` reaches nothing: {:?}",
                titles(&searched(query))
            );
        }
        let configmaps = searched("configmap").rows();
        assert_eq!(configmaps[0].title, "ConfigMaps");
        assert_eq!(configmaps[0].href, "/config/configmaps");
        assert_eq!(configmaps[0].detail, "Config · prod-east");
        assert_eq!(configmaps[0].scope, Scope::Menu);
        assert_eq!(searched("pvc").rows()[0].title, "PersistentVolumeClaims");
    }

    #[test]
    fn argo_kinds_are_indexed_under_custom_resources() {
        // The Argo CD kinds are ordinary nav entries now, so the sheet routes them to the
        // generic custom-resource pages instead of hiding them as "soon" rows.
        for (query, href) in [
            ("applicationsets", "/custom-resources/applicationsets"),
            ("appprojects", "/custom-resources/appprojects"),
        ] {
            let rows = searched(query).rows();
            assert!(
                rows.iter().any(|row| row.href == href),
                "`{query}` is not indexed at {href}: {:?}",
                titles(&searched(query))
            );
        }
    }

    #[test]
    fn the_connected_cluster_is_the_first_clusters_target() {
        let mut sheet = sheet();
        sheet.set_scope(Scope::Clusters);
        let rows = sheet.rows();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].title, "prod-east");
        assert_eq!(rows[0].detail, "cluster · nodes");
    }

    #[test]
    fn the_resting_list_stops_at_five_jumps_like_the_mockup() {
        let mut sheet = sheet();
        assert!(
            nav_rows() > 5,
            "the fixture must exceed the cap: {}",
            nav_rows()
        );
        let menu: Vec<_> = sheet
            .rows()
            .into_iter()
            .filter(|row| row.scope == Scope::Menu)
            .collect();
        assert_eq!(menu.len(), 5, "{menu:?}");
        // The one-scope view is where the rest of the family is reachable.
        sheet.set_scope(Scope::Menu);
        assert_eq!(sheet.rows().len(), nav_rows());
    }

    #[test]
    fn an_empty_query_groups_quick_actions_above_the_pages() {
        let sheet = sheet();
        let groups = sheet.groups();
        assert_eq!(
            groups.iter().map(|group| group.label).collect::<Vec<_>>(),
            vec![QUICK_ACTIONS, JUMP_TO],
            "{groups:?}"
        );
        assert_eq!(groups[0].scope, Scope::Actions);
        assert_eq!(groups[1].scope, Scope::Menu);
        // The resting list is short on purpose: no resource or cluster rows, and the jump
        // family stops at the mockup's cap.
        assert_eq!(
            sheet.rows().len(),
            1 + nav_rows().min(5),
            "{:?}",
            sheet.rows()
        );
        assert_eq!(groups[0].rows[0].title, "Refresh resources");
        assert_eq!(groups[0].rows[0].href, RELOAD);
    }

    #[test]
    fn the_five_chips_are_plain_labels_in_mockup_order() {
        let chips = sheet().chips();
        assert_eq!(
            chips.iter().map(|chip| chip.label).collect::<Vec<_>>(),
            vec!["All", "Menu", "Resources", "Clusters", "Actions"]
        );
        assert_eq!(
            chips
                .iter()
                .map(|chip| chip.scope.key())
                .collect::<Vec<_>>(),
            vec!["all", "menu", "res", "cluster", "action"]
        );
        assert!(chips[0].active, "All is the resting chip: {chips:?}");
        assert!(!chips[1..].iter().any(|chip| chip.active), "{chips:?}");
    }

    #[test]
    fn tab_cycles_the_scope_and_shift_tab_reverses() {
        assert_eq!(Scope::All.cycle(false), Scope::Menu);
        assert_eq!(Scope::Menu.cycle(false), Scope::Resources);
        assert_eq!(Scope::Clusters.cycle(false), Scope::Actions);
        assert_eq!(Scope::Actions.cycle(false), Scope::All);
        assert_eq!(Scope::All.cycle(true), Scope::Actions);
        assert_eq!(Scope::Menu.cycle(true), Scope::All);
    }

    #[test]
    fn resources_come_from_the_page_payload_and_invent_nothing() {
        let rows = [Resource::new(
            "Pods",
            "kube-system",
            "nginx-7d9",
            "/workloads/pods",
        )];
        let mut sheet = Sheet::new(targets(&nav(), &rows, "prod-east"));
        sheet.set_scope(Scope::Resources);
        // The mockup lists the scope's rows while the field is empty, up to its cap.
        assert_eq!(sheet.rows().len(), 1, "{:?}", sheet.rows());

        sheet.type_query("nginx");
        sheet.commit_if("nginx");
        let hits = sheet.rows();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].title, "nginx-7d9");
        assert_eq!(hits[0].detail, "Pods · kube-system");
        assert_eq!(hits[0].href, "/workloads/pods");

        // A namespace is matchable too, because it is part of the detail.
        let mut by_ns = Sheet::new(targets(&nav(), &rows, "prod-east"));
        by_ns.type_query("kube-system");
        by_ns.commit_if("kube-system");
        assert_eq!(by_ns.rows().len(), 1, "{:?}", by_ns.rows());

        // With no payload rows the scope stays empty instead of listing anything.
        let mut bare = sheet_without_rows();
        bare.set_scope(Scope::Resources);
        bare.type_query("nginx");
        bare.commit_if("nginx");
        assert!(bare.rows().is_empty());
        assert_eq!(bare.empty_state(), Some(NO_MATCH));
    }

    fn sheet_without_rows() -> Sheet {
        Sheet::new(targets(&nav(), &[], "prod-east"))
    }

    #[test]
    fn opening_and_closing_toggles_the_visible_state() {
        let mut sheet = sheet();
        assert!(!sheet.is_open());
        sheet.open();
        assert!(sheet.is_open());
        sheet.close();
        assert!(!sheet.is_open());
        sheet.toggle();
        assert!(sheet.is_open());
    }

    #[test]
    fn a_stale_debounce_never_overwrites_a_newer_draft() {
        let mut sheet = sheet();
        sheet.type_query("po");
        assert_eq!(sheet.query(), "", "typing alone must not query");
        assert!(sheet.commit_if("po"));
        assert_eq!(sheet.query(), "po");

        sheet.type_query("pods");
        assert!(!sheet.commit_if("po"), "a late timer must not fire");
        assert_eq!(sheet.query(), "po");
        assert!(sheet.commit());
        assert_eq!(sheet.query(), "pods");
    }

    #[test]
    fn clearing_the_query_keeps_the_sheet_open_on_its_scope() {
        let mut sheet = searched("pods");
        sheet.open();
        sheet.set_scope(Scope::Menu);
        sheet.clear_query();

        assert!(sheet.is_open(), "clear must not close the sheet");
        assert_eq!(sheet.draft(), "");
        assert_eq!(sheet.query(), "");
        assert_eq!(sheet.scope(), Scope::Menu);
        assert_eq!(sheet.active_index(), 0);
        // The query was rerun as empty, so the scope lists its resting rows again.
        assert!(!sheet.rows().is_empty());
        // A debounce timer from before the clear is stale and cannot restore the query.
        assert!(!sheet.commit_if("pods"));
        assert_eq!(sheet.query(), "");
    }

    #[test]
    fn a_query_narrows_the_rows_and_keeps_their_ids_stable() {
        let sheet = searched("pods");
        let rows = sheet.rows();
        assert_eq!(rows[0].title, "Pods");
        assert_eq!(rows[0].id, "sheet-row-0");
        assert_eq!(sheet.active_id().as_deref(), Some("sheet-row-0"));
        assert!(!rows.is_empty());
    }

    #[test]
    fn a_scope_filters_out_every_other_group() {
        let mut sheet = searched("configmap");
        sheet.set_scope(Scope::Menu);
        assert_eq!(sheet.groups().len(), 1);
        assert_eq!(sheet.groups()[0].scope, Scope::Menu);
        assert_eq!(sheet.groups()[0].label, "Menu");

        // The same query under Resources has nothing to show.
        sheet.set_scope(Scope::Resources);
        assert!(sheet.groups().is_empty());
        assert_eq!(sheet.empty_state(), Some(NO_MATCH));
    }

    #[test]
    fn every_group_is_listed_once_and_counts_its_rows() {
        let sheet = searched("s");
        let groups = sheet.groups();
        let mut scopes: Vec<Scope> = groups.iter().map(|group| group.scope).collect();
        let total: usize = groups.iter().map(|group| group.count).sum();
        assert_eq!(total, sheet.rows().len());
        scopes.dedup();
        assert_eq!(
            scopes.len(),
            groups.len(),
            "a family shows up twice: {groups:?}"
        );
        for group in &groups {
            assert_eq!(group.count, group.rows.len());
            assert!(group.rows.iter().all(|row| row.scope == group.scope));
        }
    }

    #[test]
    fn arrow_keys_walk_the_rows_and_clamp_at_the_ends() {
        let mut sheet = sheet();
        let ids: Vec<String> = sheet.rows().iter().map(|row| row.id.clone()).collect();
        assert_eq!(sheet.active_id().as_deref(), Some(ids[0].as_str()));
        sheet.press(Key::Next);
        assert_eq!(sheet.active_id().as_deref(), Some(ids[1].as_str()));
        sheet.press(Key::Prev);
        sheet.press(Key::Prev);
        assert_eq!(sheet.active_id().as_deref(), Some(ids[0].as_str()));
        sheet.press(Key::Last);
        assert_eq!(
            sheet.active_id().as_deref(),
            Some(ids[ids.len() - 1].as_str())
        );
        sheet.press(Key::Next);
        assert_eq!(
            sheet.active_id().as_deref(),
            Some(ids[ids.len() - 1].as_str())
        );
        sheet.press(Key::First);
        assert_eq!(sheet.active_id().as_deref(), Some(ids[0].as_str()));
    }

    #[test]
    fn keys_drive_the_sheet_through_one_entry_point() {
        let mut sheet = searched("namespaces");
        sheet.open();
        let rows = sheet.rows();
        assert!(!rows.is_empty());
        let accepted = sheet.press(Key::Accept).expect("the active row");
        assert_eq!(accepted.href, rows[0].href);
        assert_eq!(
            accepted.act(),
            Act::Navigate {
                href: rows[0].href.clone()
            },
            "a menu row is a route, not an object"
        );
        // A closed sheet navigates nowhere, and Escape is what closes it.
        sheet.press(Key::Close);
        assert!(!sheet.is_open());
        assert!(sheet.press(Key::Accept).is_none());
    }

    #[test]
    fn a_resource_row_names_the_object_it_opens() {
        let resources = [Resource::new(
            "ConfigMaps",
            "prod",
            "api-settings",
            "/config/configmaps",
        )];
        let mut sheet = Sheet::new(targets(&nav(), &resources, "prod-east"));
        sheet.set_scope(Scope::Resources);
        sheet.open();
        let rows = sheet.rows();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].name, "api-settings");
        assert_eq!(rows[0].namespace, "prod");
        // The row carries the object, not just its page: the shell needs both to select it.
        assert_eq!(
            rows[0].act(),
            Act::Inspect {
                href: "/config/configmaps".to_owned(),
                namespace: "prod".to_owned(),
                name: "api-settings".to_owned(),
            }
        );
    }

    #[test]
    fn a_miss_explains_itself_and_an_empty_index_prompts() {
        let sheet = searched("zzzz-no-such-kind");
        assert!(sheet.rows().is_empty());
        assert_eq!(sheet.empty_state(), Some(NO_MATCH));

        let mut empty = Sheet::new(Vec::new());
        assert_eq!(empty.empty_state(), Some(EMPTY_QUERY));
        assert_eq!(empty.chips().len(), 5, "chips never depend on the index");
        assert!(empty.press(Key::Accept).is_none());
        empty.open();
        assert!(empty.press(Key::Accept).is_none());
    }

    #[test]
    fn scope_keys_round_trip_for_dom_handlers() {
        for scope in Scope::ALL {
            assert_eq!(Scope::from_key(scope.key()), Some(scope));
        }
        assert_eq!(Scope::from_key("workloads"), None);
        assert_eq!(Scope::from_key("namespaces"), None);
    }

    #[test]
    fn the_refresh_action_is_reachable_by_name_and_by_scope() {
        let hits = searched("refresh");
        assert_eq!(hits.rows()[0].href, RELOAD);
        assert_eq!(hits.rows()[0].scope, Scope::Actions);
        assert_eq!(hits.rows()[0].detail, "Action");

        let mut sheet = sheet();
        sheet.set_scope(Scope::Actions);
        assert_eq!(sheet.groups()[0].label, "Actions");
        assert_eq!(sheet.rows().len(), 1);
    }
}
