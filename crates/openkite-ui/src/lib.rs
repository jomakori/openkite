//! OpenKite console UI: shell, navigation and the page surfaces rendered inside it.

/// Release version stamped at build time, bare semver (no leading `v`).
pub const VERSION: &str = env!("OPENKITE_VERSION");

/// Human-facing version label; the `v` is added at display time only.
pub fn version_label() -> String {
    format!("v{VERSION}")
}

pub mod access;
pub mod actions_view;
pub mod board;
pub mod nav;
pub mod shell;

pub use access::{DeniedPanel, Permissions, Verb as AccessVerb};
pub use board::{apply, Outcome};
pub use nav::{
    build_nav, coverage_gaps, entry_for_path, CatalogueKind, NavEntry, NavGroup, CATALOGUE, VIEWS,
};
pub use shell::{
    AppShell, AppShellProps, Connection, Counts, NavLayout, SearchOrb, SearchOrbProps,
};
pub mod namespace_filter;
pub use namespace_filter::{namespace_filter, set_namespace_filter, NAMESPACE_FILTER};

pub mod age;
pub use age::format_age;

pub mod chart;
pub mod detail;
pub mod dock_target;
pub mod inspector;
pub mod inspector_view;
pub mod logs;
pub mod logs_view;
pub mod manifest_edit;
pub mod manifest_edit_view;
pub mod menu;
pub mod metrics;
pub mod overview;
pub mod overview_view;
pub mod palette;
pub mod palette_view;
pub mod portforward;
pub mod portforward_view;
pub mod schema_form;
pub mod schema_form_view;
pub mod search_sheet;
pub mod search_sheet_view;
pub mod settings;
pub mod settings_view;
pub mod table;
pub mod table_columns;
pub mod table_view;
pub mod term;
pub mod term_view;
pub mod terminal;
pub mod terminal_view;

pub use inspector::{
    action_bar, actions_for, default_schema, has_tab, tab_ids, tabs_for, Container, Detail, Event,
    InspectorData, InspectorState, Manifest, MetricCard, QuickAction, Range, ResourceLink,
    SchemaNode, Tab,
};
pub use inspector_view::{Inspector, InspectorProps};
pub use logs::{DockAction, DockTab, Level, LogDock, LogLine, LogPane, PodChoice};
pub use logs_view::{Dock, DockProps};
// The host descriptor is wire data, but every view that asks "can I offer this?" needs the type,
// so the UI hands it on rather than making each shell import `openkite_api` too.
pub use manifest_edit::{
    diff, highlight, lint, Conflict, Diagnostic, FieldChange, Lint, ManifestEdit, Phase, Severity,
    FIELD_MANAGER,
};
pub use manifest_edit_view::{ManifestEditor, ManifestEditorProps};
pub use openkite_api::host::{HostCapabilities, HostCapability, HostFeature};
pub use overview::{
    BoardAction, CapacityGauge, Interest, Lane, NodeRow, OverviewData, OverviewLayout, ProblemRow,
    Size, WidgetId,
};
pub use overview_view::{Overview, OverviewProps};
pub use palette::{Command, Entry, Hit, Palette, COMMANDS, RESULT_LIMIT};
pub use palette_view::{PaletteOverlay, PaletteOverlayProps};
pub use portforward::{PortForwardAction, PortForwardPane};
pub use portforward_view::{PortForwards, PortForwardsProps};
pub use search_sheet::{Chip, Group as SearchGroup, Key as SearchKey, Scope, Sheet, Target};
pub use search_sheet_view::{SearchSheet, SearchSheetProps};
// `Density` already names the table row density, so the settings one stays qualified.
pub use settings::{
    builtin_theme_css, builtin_themes, parse_zed_theme, preferred_range, set_preferred_range,
    theme_boot_script, Appearance, Settings, Theme, ThemeError, SHORTCUTS, TOKENS,
};
pub use settings_view::{SettingsSheet, SettingsSheetProps, ThemeScope, ThemeScopeProps};
pub use table::{columns, Column, Density, Row, RowEffect, RowPart, Sort, SortDir, TableState};
pub use table_view::{ResourceTable, ResourceTableProps};
pub use term::{TermAction, TermKind, TermLine, TermOutcome, TermPane, TermRequest};
pub use term_view::{TerminalPane, TerminalPaneProps};
pub use terminal::{TerminalChunk, TerminalSession, TerminalStatus};
pub use terminal_view::{Terminal, TerminalProps};
