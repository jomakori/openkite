//! Catalogue-driven navigation: the sidebar tree derives from the curated resource catalogue.

use std::borrow::Cow;

/// One curated resource kind as the navigation tree sees it.
#[derive(Clone, PartialEq, Debug)]
pub struct CatalogueKind {
    pub key: Cow<'static, str>,
    pub label: Cow<'static, str>,
    pub group: &'static str,
    pub icon: &'static str,
}

/// Builds one curated row, keeping the table below readable.
const fn curated(
    key: &'static str,
    label: &'static str,
    group: &'static str,
    icon: &'static str,
) -> CatalogueKind {
    CatalogueKind {
        key: Cow::Borrowed(key),
        label: Cow::Borrowed(label),
        group,
        icon,
    }
}

/// Title of the top-level section reserved for plugin-provided console surfaces.
pub const PLUGINS_GROUP: &str = "Plugins";

/// Groups in their curated order; the reference prototype's, minus the Argo CD category —
/// those kinds are ordinary custom resources now.
pub const GROUP_ORDER: &[&str] = &[
    "Cluster",
    "Workloads",
    "Config",
    "Network",
    "Storage",
    "Access Control",
    "Definitions",
    PLUGINS_GROUP,
];

/// Sprite symbol the fallback icon lookup uses when no curated kind matches.
pub const GENERIC_ICON: &str = "apps";

/// The resource catalogue, in curated order.
pub const CATALOGUE: &[CatalogueKind] = &[
    curated("nodes", "Nodes", "Cluster", "node"),
    curated("namespaces", "Namespaces", "Cluster", "cluster"),
    curated("events", "Events", "Cluster", "warn"),
    curated("pods", "Pods", "Workloads", "pods"),
    curated("deployments", "Deployments", "Workloads", "deploy"),
    curated("daemonsets", "DaemonSets", "Workloads", "node"),
    curated("statefulsets", "StatefulSets", "Workloads", "storage"),
    curated("replicasets", "ReplicaSets", "Workloads", "deploy"),
    curated("jobs", "Jobs", "Workloads", "check"),
    curated("cronjobs", "CronJobs", "Workloads", "clock"),
    curated("configmaps", "ConfigMaps", "Config", "config"),
    curated("secrets", "Secrets", "Config", "config"),
    curated("hpas", "HPA", "Config", "scale"),
    curated("services", "Services", "Network", "services"),
    curated("ingresses", "Ingresses", "Network", "network"),
    curated("networkpolicies", "NetworkPolicies", "Network", "network"),
    curated("pvcs", "PersistentVolumeClaims", "Storage", "storage"),
    curated("pvs", "PersistentVolumes", "Storage", "storage"),
    curated("storageclasses", "StorageClasses", "Storage", "storage"),
    curated(
        "serviceaccounts",
        "ServiceAccounts",
        "Access Control",
        "projects",
    ),
    curated("roles", "Roles", "Access Control", "projects"),
    curated("clusterroles", "ClusterRoles", "Access Control", "projects"),
    curated("rolebindings", "RoleBindings", "Access Control", "projects"),
    curated("crds", "Definitions", "Definitions", "projects"),
    curated("certificates", "Certificates", "Definitions", "check"),
    curated(
        "servicemonitors",
        "ServiceMonitors",
        "Definitions",
        "network",
    ),
    curated("applications", "Applications", "Definitions", "argo"),
    curated("applicationsets", "ApplicationSets", "Definitions", "argo"),
    curated("appprojects", "Projects", "Definitions", "projects"),
];

/// The GVKs curation knows by name: served group, served kind, and the row key it maps to.
const CURATED_GVKS: &[(&str, &str, &str)] = &[
    ("", "Node", "nodes"),
    ("", "Namespace", "namespaces"),
    ("", "Event", "events"),
    ("", "Pod", "pods"),
    ("apps", "Deployment", "deployments"),
    ("apps", "DaemonSet", "daemonsets"),
    ("apps", "StatefulSet", "statefulsets"),
    ("apps", "ReplicaSet", "replicasets"),
    ("batch", "Job", "jobs"),
    ("batch", "CronJob", "cronjobs"),
    ("", "ConfigMap", "configmaps"),
    ("", "Secret", "secrets"),
    ("autoscaling", "HorizontalPodAutoscaler", "hpas"),
    ("", "Service", "services"),
    ("networking.k8s.io", "Ingress", "ingresses"),
    ("networking.k8s.io", "NetworkPolicy", "networkpolicies"),
    ("", "PersistentVolumeClaim", "pvcs"),
    ("", "PersistentVolume", "pvs"),
    ("storage.k8s.io", "StorageClass", "storageclasses"),
    ("", "ServiceAccount", "serviceaccounts"),
    ("rbac.authorization.k8s.io", "Role", "roles"),
    ("rbac.authorization.k8s.io", "ClusterRole", "clusterroles"),
    ("rbac.authorization.k8s.io", "RoleBinding", "rolebindings"),
    ("apiextensions.k8s.io", "CustomResourceDefinition", "crds"),
    ("cert-manager.io", "Certificate", "certificates"),
    ("monitoring.coreos.com", "ServiceMonitor", "servicemonitors"),
    ("argoproj.io", "Application", "applications"),
    ("argoproj.io", "ApplicationSet", "applicationsets"),
    ("argoproj.io", "AppProject", "appprojects"),
];

/// The served `(group, kind)` curation maps `key` to, if curation knows the key.
pub fn curated_gvk(key: &str) -> Option<(&'static str, &'static str)> {
    CURATED_GVKS
        .iter()
        .find(|(_, _, curated_key)| *curated_key == key)
        .map(|(group, kind, _)| (*group, *kind))
}

/// The curated catalogue row for `key`, if it is curated.
pub fn curated_kind(key: &str) -> Option<&'static CatalogueKind> {
    CATALOGUE.iter().find(|kind| kind.key.as_ref() == key)
}

/// The nav path for a curated kind key.
pub fn kind_path(key: &str) -> Option<String> {
    curated_kind(key).map(|kind| entry_path(kind.group, &kind.key))
}

impl CatalogueKind {
    /// One served GVK as the nav sees it, when curation names it.
    ///
    /// A GVK [`CURATED_GVKS`] names returns its curated [`CATALOGUE`] row, so the routes,
    /// counts and labels the console ships survive discovery. Any other GVK is uncurated
    /// and returns `None`: discovery never invents a nav row or route for it.
    pub fn from_served(group: &str, kind: &str, _plural: &str) -> Option<Self> {
        let curated_key = CURATED_GVKS
            .iter()
            .find(|(served_group, served_kind, _)| *served_group == group && *served_kind == kind)
            .map(|(_, _, key)| *key)?;
        CATALOGUE
            .iter()
            .find(|row| row.key.as_ref() == curated_key)
            .cloned()
    }
}

/// A non-kind entry that still appears in the nav.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CatalogueView {
    pub label: &'static str,
    pub icon: &'static str,
    pub path: &'static str,
    pub group: &'static str,
    pub enabled: bool,
}

/// Views the reference shows beside the kinds; disabled ones are product placeholders.
pub const VIEWS: &[CatalogueView] = &[CatalogueView {
    label: "Overview",
    icon: "cluster",
    path: "/overview",
    group: "Cluster",
    enabled: true,
}];

/// One row of the navigation tree.
#[derive(Clone, PartialEq, Debug)]
pub struct NavEntry {
    pub label: String,
    pub icon: &'static str,
    pub path: String,
    /// Set for resource kinds; the key a counts frame is looked up by.
    pub badge_kind: Option<String>,
    pub enabled: bool,
    /// False for curated kinds routed by URL but not listed as sidebar rows.
    pub sidebar: bool,
}

/// A titled group of rows.
#[derive(Clone, PartialEq, Debug)]
pub struct NavGroup {
    pub title: &'static str,
    pub entries: Vec<NavEntry>,
}

impl NavGroup {
    /// The rows the sidebar lists for this group.
    pub fn sidebar_entries(&self) -> impl Iterator<Item = &NavEntry> {
        self.entries.iter().filter(|entry| entry.sidebar)
    }
}

/// Sprite symbol id for a catalogue kind, falling back to the generic resource icon.
pub fn icon_for(key: &str) -> &'static str {
    CATALOGUE
        .iter()
        .find(|kind| kind.key.as_ref() == key)
        .map(|kind| kind.icon)
        .unwrap_or(GENERIC_ICON)
}

/// Lower-case, dash-separated form of a group title, used as the first path segment.
pub fn group_slug(group: &str) -> String {
    // Definitions keeps the existing custom-resources routes.
    if group == "Definitions" {
        return "custom-resources".to_owned();
    }
    let slug: String = group
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    slug.split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// Builds a nav route for `key` under `group`. Public so callers outside the nav
/// tree (the hydration client's `BoardAction::OpenKind` handler) can route to the
/// same place the sidebar does without hand-building a URL.
pub fn entry_path(group: &str, key: &str) -> String {
    if key == "events" {
        return "/events".to_owned();
    }
    format!("/{}/{}", group_slug(group), key)
}

/// Builds the tree from the curated catalogue only: curated group order, catalogue order
/// inside a group. Kinds outside [`CATALOGUE`] are ignored and never routed.
pub fn build_nav(kinds: &[CatalogueKind], views: &[CatalogueView]) -> Vec<NavGroup> {
    let mut groups: Vec<NavGroup> = Vec::new();
    for title in GROUP_ORDER {
        let mut entries: Vec<NavEntry> = views
            .iter()
            .filter(|v| v.group == *title)
            .map(|v| NavEntry {
                label: v.label.to_owned(),
                icon: v.icon,
                path: v.path.to_string(),
                badge_kind: None,
                enabled: v.enabled,
                sidebar: v.enabled,
            })
            .collect();
        entries.extend(
            CATALOGUE
                .iter()
                .filter(|row| row.group == *title)
                .filter(|row| {
                    kinds
                        .iter()
                        .any(|kind| kind.key.as_ref() == row.key.as_ref())
                })
                .map(|kind| NavEntry {
                    label: kind.label.to_string(),
                    icon: kind.icon,
                    path: entry_path(title, kind.key.as_ref()),
                    badge_kind: Some(kind.key.to_string()),
                    enabled: true,
                    sidebar: kind.group != "Definitions" || kind.key == "crds",
                }),
        );
        if !entries.is_empty() || *title == PLUGINS_GROUP {
            groups.push(NavGroup { title, entries });
        }
    }
    groups
}

/// Kinds the tree failed to route. Empty means curated nav coverage holds.
pub fn coverage_gaps(kinds: &[CatalogueKind], groups: &[NavGroup]) -> Vec<String> {
    let routed: std::collections::BTreeSet<&str> = groups
        .iter()
        .flat_map(|g| g.entries.iter())
        .filter_map(|e| e.badge_kind.as_deref())
        .collect();
    kinds
        .iter()
        .filter(|kind| {
            CATALOGUE
                .iter()
                .any(|row| row.key.as_ref() == kind.key.as_ref())
        })
        .map(|k| k.key.to_string())
        .filter(|k| !routed.contains(k.as_str()))
        .collect()
}

/// The group and row a path resolves to, for breadcrumbs and the active state.
pub fn entry_for_path<'a>(
    groups: &'a [NavGroup],
    path: &str,
) -> Option<(&'a NavGroup, &'a NavEntry)> {
    groups
        .iter()
        .find_map(|g| g.entries.iter().find(|e| e.path == path).map(|e| (g, e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uncurated_kind_is_ignored_even_with_a_curated_group() {
        let mut kinds = CATALOGUE.to_vec();
        kinds.push(curated("widgets", "Widgets", "Workloads", "apps"));
        let groups = build_nav(&kinds, VIEWS);
        assert!(groups.iter().all(|g| g.title != "Other"));
        assert!(entry_for_path(&groups, "/other/widgets").is_none());
        assert!(entry_for_path(&groups, "/workloads/widgets").is_none());
        let routed: Vec<&str> = groups
            .iter()
            .flat_map(|g| g.entries.iter())
            .filter_map(|e| e.badge_kind.as_deref())
            .collect();
        assert!(!routed.contains(&"widgets"));
        assert_eq!(routed.len(), CATALOGUE.len());
        assert!(coverage_gaps(&kinds, &groups).is_empty());
    }

    #[test]
    fn served_kinds_keep_curated_rows_in_catalogue_order() {
        let served = [
            ("apps", "StatefulSet", "statefulsets"),
            ("example.com", "Widget", "widgets"),
            ("apps", "Deployment", "deployments"),
        ];
        let kinds: Vec<CatalogueKind> = served
            .iter()
            .filter_map(|(group, kind, plural)| CatalogueKind::from_served(group, kind, plural))
            .collect();
        assert_eq!(kinds.len(), 2, "the uncurated widget is dropped");
        assert_eq!(kinds[0].label, "StatefulSets");
        assert_eq!(kinds[0].key, "statefulsets");
        assert_eq!(kinds[0].group, "Workloads");
        assert!(CatalogueKind::from_served("example.com", "Widget", "widgets").is_none());

        let groups = build_nav(&kinds, VIEWS);
        let workloads = groups
            .iter()
            .find(|g| g.title == "Workloads")
            .expect("workloads group");
        let keys: Vec<&str> = workloads
            .entries
            .iter()
            .filter_map(|e| e.badge_kind.as_deref())
            .collect();
        assert_eq!(
            keys,
            ["deployments", "statefulsets"],
            "served curated kinds follow the catalogue's order"
        );

        assert!(groups.iter().all(|g| g.title != "Other"));
        assert!(entry_for_path(&groups, "/other/widgets").is_none());
        assert!(entry_for_path(&groups, "/workloads/widgets").is_none());
        assert!(coverage_gaps(&kinds, &groups).is_empty());
    }

    #[test]
    fn helm_is_not_in_the_curated_nav_and_crds_keep_their_path() {
        let groups = build_nav(CATALOGUE, VIEWS);
        let paths: Vec<&str> = groups
            .iter()
            .flat_map(|g| g.entries.iter())
            .map(|e| e.path.as_str())
            .collect();
        assert!(!paths.contains(&"/helm/helm"), "{paths:?}");
        assert!(paths.contains(&"/custom-resources/crds"), "{paths:?}");
        assert!(CATALOGUE.iter().all(|kind| kind.key != "helm"));
    }

    #[test]
    fn every_catalogue_kind_is_routed_exactly_once() {
        let groups = build_nav(CATALOGUE, VIEWS);
        assert!(
            coverage_gaps(CATALOGUE, &groups).is_empty(),
            "unrouted kinds: {:?}",
            coverage_gaps(CATALOGUE, &groups)
        );
        let keys: Vec<&str> = groups
            .iter()
            .flat_map(|g| g.entries.iter())
            .filter_map(|e| e.badge_kind.as_deref())
            .collect();
        assert_eq!(keys.len(), CATALOGUE.len());
    }

    #[test]
    fn paths_are_unique() {
        let groups = build_nav(CATALOGUE, VIEWS);
        let mut seen = std::collections::BTreeSet::new();
        for entry in groups.iter().flat_map(|g| g.entries.iter()) {
            assert!(
                seen.insert(entry.path.clone()),
                "duplicate path {}",
                entry.path
            );
            assert!(
                entry.path.starts_with('/'),
                "path must be absolute: {}",
                entry.path
            );
        }
    }

    #[test]
    fn groups_follow_the_curated_order() {
        let groups = build_nav(CATALOGUE, VIEWS);
        let titles: Vec<&str> = groups.iter().map(|g| g.title).collect();
        assert_eq!(titles, GROUP_ORDER);
    }

    #[test]
    fn kinds_keep_catalogue_order_inside_a_group() {
        let groups = build_nav(CATALOGUE, VIEWS);
        let workloads = groups
            .iter()
            .find(|g| g.title == "Workloads")
            .expect("workloads group");
        let keys: Vec<&str> = workloads
            .entries
            .iter()
            .filter_map(|e| e.badge_kind.as_deref())
            .collect();
        let expected: Vec<&str> = CATALOGUE
            .iter()
            .filter(|k| k.group == "Workloads")
            .map(|k| k.key.as_ref())
            .collect();
        assert_eq!(keys, expected);
    }

    #[test]
    fn views_render_before_kinds_in_their_group() {
        let groups = build_nav(CATALOGUE, VIEWS);
        let cluster = groups
            .iter()
            .find(|g| g.title == "Cluster")
            .expect("cluster group");
        assert_eq!(
            cluster.entries.first().map(|e| e.label.as_str()),
            Some("Overview")
        );
        assert_eq!(
            cluster
                .entries
                .first()
                .and_then(|e| e.badge_kind.as_deref()),
            None
        );
    }

    #[test]
    fn argo_kinds_are_plain_custom_resources() {
        // The Argo CD kinds are registered exactly like Certificates and ServiceMonitors:
        // curated rows in the Definitions group, routed by their plural like every
        // other kind, and no category of their own left in the tree.
        let served = [
            ("argoproj.io", "Application", "applications"),
            ("argoproj.io", "ApplicationSet", "applicationsets"),
            ("argoproj.io", "AppProject", "appprojects"),
        ];
        let kinds: Vec<CatalogueKind> = served
            .iter()
            .filter_map(|(group, kind, plural)| CatalogueKind::from_served(group, kind, plural))
            .collect();
        let groups = build_nav(&kinds, VIEWS);

        assert!(
            groups.iter().all(|g| g.title != "Argo CD"),
            "argo kinds built a category of their own"
        );
        let custom = groups
            .iter()
            .find(|g| g.title == "Definitions")
            .expect("argo kinds are missing from Definitions");
        let labels: Vec<&str> = custom.entries.iter().map(|e| e.label.as_str()).collect();
        assert_eq!(labels, ["Applications", "ApplicationSets", "Projects"]);
        let paths: Vec<&str> = custom.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "/custom-resources/applications",
                "/custom-resources/applicationsets",
                "/custom-resources/appprojects",
            ]
        );
        assert!(custom.entries.iter().all(|e| e.enabled));
    }

    #[test]
    fn group_slug_is_path_safe() {
        assert_eq!(group_slug("Access Control"), "access-control");
        assert_eq!(group_slug("Definitions"), "custom-resources");
    }

    #[test]
    fn plugins_section_is_empty_and_unrouted() {
        let groups = build_nav(CATALOGUE, VIEWS);
        let plugins = groups
            .iter()
            .find(|g| g.title == PLUGINS_GROUP)
            .expect("plugins section");
        assert!(plugins.entries.is_empty());
        assert!(entry_for_path(&groups, "/plugins").is_none());
    }

    #[test]
    fn definitions_group_lists_the_definitions_page() {
        let groups = build_nav(CATALOGUE, VIEWS);
        let definitions = groups
            .iter()
            .find(|g| g.title == "Definitions")
            .expect("definitions group");
        let sidebar: Vec<&str> = definitions
            .sidebar_entries()
            .map(|e| e.label.as_str())
            .collect();
        assert_eq!(sidebar, ["Definitions"]);
        assert_eq!(
            definitions.entries.first().map(|e| e.path.as_str()),
            Some("/custom-resources/crds")
        );
    }

    #[test]
    fn events_entry_uses_the_dedicated_events_route() {
        assert_eq!(entry_path("Cluster", "events"), "/events");
    }

    #[test]
    fn every_nav_icon_exists_in_the_sprite() {
        let sprite =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icons.svg"))
                .expect("icons sprite");
        for kind in CATALOGUE {
            assert!(
                sprite.contains(&format!("id=\"i-{}\"", kind.icon)),
                "missing kind icon i-{}",
                kind.icon
            );
        }
        for view in VIEWS {
            assert!(
                sprite.contains(&format!("id=\"i-{}\"", view.icon)),
                "missing view icon i-{}",
                view.icon
            );
        }
        for chrome in ["menu", "search", "chevron", "cluster"] {
            assert!(
                sprite.contains(&format!("id=\"i-{chrome}\"")),
                "missing chrome icon i-{chrome}"
            );
        }
    }
}
