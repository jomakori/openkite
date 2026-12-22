//! Pure reducer from `BoardAction` to `OverviewLayout` changes.
//!
//! `apply` is the only entry point: it mutates the layout in place and
//! returns an `Outcome` for the actions that are not a layout change (page
//! navigation, opening a resource kind, clearing the namespace filter). The
//! caller owns the layout's storage and lifecycle; this module only knows
//! how to turn one action into one state transition.

use crate::overview::{BoardAction, Group, Lane, OverviewLayout, WidgetId};

/// Side effect the caller must perform after `apply` returns. Everything
/// else is already reflected in the mutated `OverviewLayout`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// Nothing for the caller to do; the layout mutation is the whole effect.
    None,
    /// Navigate to this path (a `Goto` action, e.g. a specific pod or node).
    Navigate(String),
    /// Open the resource list for this kind (e.g. `"pods"`, `"nodes"`).
    OpenKind(&'static str),
    /// Open a served kind with the predicate/chip label an attention tile carries.
    OpenFiltered {
        kind: &'static str,
        filter: String,
        label: String,
    },
    /// Clear the active namespace filter.
    ClearNamespaces,
}

/// Applies one `BoardAction` to `layout`, returning any outcome the caller
/// must still act on. Every variant is handled explicitly; there is no
/// catch-all, so a new `BoardAction` fails to compile here until it is
/// given a rule.
pub fn apply(layout: &mut OverviewLayout, action: BoardAction) -> Outcome {
    match action {
        BoardAction::ToggleEdit => {
            layout.editing = !layout.editing;
            Outcome::None
        }
        BoardAction::Move { id, delta } => {
            move_within_order(layout, id, delta);
            Outcome::None
        }
        BoardAction::SwapLane(id) => {
            swap_lane(layout, id);
            Outcome::None
        }
        BoardAction::ToggleSize(id) => {
            layout.toggle_size(id);
            Outcome::None
        }
        BoardAction::Hide(id) => {
            layout.hide(id);
            Outcome::None
        }
        BoardAction::Show(id) => {
            layout.show(id);
            Outcome::None
        }
        BoardAction::Reset => {
            *layout = OverviewLayout::default();
            Outcome::None
        }
        BoardAction::Threshold(n) => {
            layout.threshold = n.clamp(1, 10);
            Outcome::None
        }
        BoardAction::Goto(path) => Outcome::Navigate(path),
        BoardAction::OpenKind(kind) => Outcome::OpenKind(kind),
        BoardAction::OpenFiltered {
            kind,
            filter,
            label,
        } => Outcome::OpenFiltered {
            kind,
            filter,
            label,
        },
        BoardAction::Drop { id, lane, before } => {
            layout.drop_into_lane(id, lane, before);
            Outcome::None
        }
        BoardAction::ClearNamespaces => Outcome::ClearNamespaces,
    }
}

/// Moves `id` within `layout.order` by `delta` slots, one adjacent swap at a
/// time. A swap only happens when the neighbour in that direction has the
/// same effective size (`layout.size`) as `id` — a Full widget is a wall a
/// Half widget cannot cross, and vice versa — so hitting an incompatible
/// neighbour (or the end of `order`) stops the move early and the remaining
/// steps are simply dropped. `id` never leaves `order` and `order` stays a
/// permutation of its previous contents throughout.
fn move_within_order(layout: &mut OverviewLayout, id: WidgetId, delta: isize) {
    let dir = delta.signum();
    if dir == 0 {
        return;
    }
    let size = layout.size(id);
    for _ in 0..delta.unsigned_abs() {
        let Some(idx) = layout.order.iter().position(|w| *w == id) else {
            return;
        };
        let next = idx as isize + dir;
        if next < 0 || next as usize >= layout.order.len() {
            break;
        }
        let neighbour = layout.order[next as usize];
        if layout.size(neighbour) != size {
            break;
        }
        layout.order.swap(idx, next as usize);
    }
}

/// Flips `id` between lanes. When no explicit lane is recorded yet, resolves
/// the current one the same way `OverviewLayout::groups` does, so the first
/// click moves it away from where it is actually rendered rather than from
/// an arbitrary default.
fn swap_lane(layout: &mut OverviewLayout, id: WidgetId) {
    let current = layout
        .lanes
        .get(&id)
        .copied()
        .unwrap_or_else(|| resolved_lane(layout, id));
    let next = match current {
        Lane::Left => Lane::Right,
        Lane::Right => Lane::Left,
    };
    layout.lanes.insert(id, next);
}

/// Where `id` actually renders today, per `OverviewLayout::groups`. Full
/// widgets and widgets not currently in any band fall back to `Lane::Left`;
/// that fallback only matters if `SwapLane` is ever sent for such a widget,
/// which the view does not do.
fn resolved_lane(layout: &OverviewLayout, id: WidgetId) -> Lane {
    layout
        .groups()
        .into_iter()
        .find_map(|group| match group {
            Group::Band { left, right } => {
                if left.contains(&id) {
                    Some(Lane::Left)
                } else if right.contains(&id) {
                    Some(Lane::Right)
                } else {
                    None
                }
            }
            Group::Full(_) => None,
        })
        .unwrap_or(Lane::Left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overview::Size;

    // Default order is [Attention(F), Usage(F), Problems(H), Restarts(H),
    // Capacity(H), Nodes(H), Health(H), Events(F)].

    #[test]
    fn toggle_edit_round_trips() {
        let mut layout = OverviewLayout::default();
        assert!(!layout.editing);

        let outcome = apply(&mut layout, BoardAction::ToggleEdit);
        assert!(layout.editing);
        assert_eq!(outcome, Outcome::None);

        apply(&mut layout, BoardAction::ToggleEdit);
        assert!(!layout.editing);
    }

    #[test]
    fn move_clamps_at_both_ends() {
        let mut layout = OverviewLayout::default();
        let before = layout.order.clone();

        // First entry, moving left: nothing to swap with.
        apply(
            &mut layout,
            BoardAction::Move {
                id: WidgetId::Attention,
                delta: -1,
            },
        );
        assert_eq!(layout.order, before);

        // Last entry, moving right: nothing to swap with.
        apply(
            &mut layout,
            BoardAction::Move {
                id: WidgetId::Events,
                delta: 1,
            },
        );
        assert_eq!(layout.order, before);
    }

    #[test]
    fn move_by_delta_three_lands_three_slots_over() {
        let mut layout = OverviewLayout::default();

        apply(
            &mut layout,
            BoardAction::Move {
                id: WidgetId::Problems,
                delta: 3,
            },
        );

        assert_eq!(
            layout.order,
            vec![
                WidgetId::Attention,
                WidgetId::Usage,
                WidgetId::Restarts,
                WidgetId::Capacity,
                WidgetId::Nodes,
                WidgetId::Problems,
                WidgetId::Health,
                WidgetId::Events,
            ]
        );
        // Still every widget, each exactly once.
        let mut sorted = layout.order.clone();
        sorted.sort();
        let mut expected = WidgetId::ALL.to_vec();
        expected.sort();
        assert_eq!(sorted, expected);
    }

    #[test]
    fn move_refuses_to_cross_a_full_boundary_but_passes_compatible_neighbours() {
        let mut layout = OverviewLayout::default();

        // Problems is Half; a run of four Half widgets (Restarts, Capacity,
        // Nodes, Health) separates it from the Full Events widget.
        // Asking for 10 steps should walk past every compatible neighbour
        // and then stop dead at the Full boundary instead of crossing it.
        apply(
            &mut layout,
            BoardAction::Move {
                id: WidgetId::Problems,
                delta: 10,
            },
        );

        assert_eq!(
            layout.order,
            vec![
                WidgetId::Attention,
                WidgetId::Usage,
                WidgetId::Restarts,
                WidgetId::Capacity,
                WidgetId::Nodes,
                WidgetId::Health,
                WidgetId::Problems,
                WidgetId::Events,
            ],
            "Problems should sit right before Events, never after it"
        );
    }

    #[test]
    fn swap_lane_resolves_the_rendered_lane_before_flipping_it() {
        let mut layout = OverviewLayout::default();
        // No explicit lane recorded yet; per the weight-balanced packing in
        // `groups()`, Capacity resolves to Left on a fresh default layout.
        assert_eq!(layout.lanes.get(&WidgetId::Capacity), None);

        apply(&mut layout, BoardAction::SwapLane(WidgetId::Capacity));
        assert_eq!(layout.lanes.get(&WidgetId::Capacity), Some(&Lane::Right));

        apply(&mut layout, BoardAction::SwapLane(WidgetId::Capacity));
        assert_eq!(layout.lanes.get(&WidgetId::Capacity), Some(&Lane::Left));
    }

    #[test]
    fn toggle_size_to_full_clears_the_explicit_lane() {
        let mut layout = OverviewLayout::default();
        layout.lanes.insert(WidgetId::Capacity, Lane::Right);

        apply(&mut layout, BoardAction::ToggleSize(WidgetId::Capacity));

        assert_eq!(layout.size(WidgetId::Capacity), Size::Full);
        assert_eq!(layout.lanes.get(&WidgetId::Capacity), None);

        // Flipping back to Half does not resurrect the old lane.
        apply(&mut layout, BoardAction::ToggleSize(WidgetId::Capacity));
        assert_eq!(layout.size(WidgetId::Capacity), Size::Half);
        assert_eq!(layout.lanes.get(&WidgetId::Capacity), None);
    }

    #[test]
    fn hide_then_show_preserves_position_order_sizes_and_lanes() {
        let mut layout = OverviewLayout::default();
        layout.lanes.insert(WidgetId::Capacity, Lane::Right);
        layout.sizes.insert(WidgetId::Nodes, Size::Full);
        let order_before = layout.order.clone();
        let sizes_before = layout.sizes.clone();
        let lanes_before = layout.lanes.clone();

        apply(&mut layout, BoardAction::Hide(WidgetId::Capacity));
        assert!(layout.hidden.contains(&WidgetId::Capacity));
        assert!(!layout.visible().contains(&WidgetId::Capacity));
        assert_eq!(layout.order, order_before, "Hide must not touch order");
        assert_eq!(layout.sizes, sizes_before, "Hide must not touch sizes");
        assert_eq!(layout.lanes, lanes_before, "Hide must not touch lanes");

        apply(&mut layout, BoardAction::Show(WidgetId::Capacity));
        assert!(!layout.hidden.contains(&WidgetId::Capacity));
        assert_eq!(
            layout.order, order_before,
            "Show must restore the original position"
        );
        assert_eq!(layout.sizes, sizes_before);
        assert_eq!(layout.lanes, lanes_before);
    }

    #[test]
    fn hiding_twice_does_not_duplicate_the_entry() {
        let mut layout = OverviewLayout::default();
        apply(&mut layout, BoardAction::Hide(WidgetId::Capacity));
        apply(&mut layout, BoardAction::Hide(WidgetId::Capacity));
        assert_eq!(
            layout
                .hidden
                .iter()
                .filter(|w| **w == WidgetId::Capacity)
                .count(),
            1
        );
    }

    #[test]
    fn reset_restores_every_widget_in_default_order_with_editing_cleared() {
        let mut layout = OverviewLayout::default();
        apply(&mut layout, BoardAction::ToggleEdit);
        apply(&mut layout, BoardAction::Hide(WidgetId::Nodes));
        apply(
            &mut layout,
            BoardAction::Move {
                id: WidgetId::Problems,
                delta: 2,
            },
        );
        apply(&mut layout, BoardAction::ToggleSize(WidgetId::Capacity));
        apply(&mut layout, BoardAction::SwapLane(WidgetId::Health));
        apply(&mut layout, BoardAction::Threshold(9));
        assert_ne!(
            layout,
            OverviewLayout::default(),
            "sanity: state did change"
        );

        apply(&mut layout, BoardAction::Reset);

        assert_eq!(layout, OverviewLayout::default());
        assert!(!layout.editing);
        assert_eq!(layout.order, WidgetId::ALL.to_vec());
    }

    #[test]
    fn threshold_clamps_to_one_and_ten() {
        let mut layout = OverviewLayout::default();

        apply(&mut layout, BoardAction::Threshold(0));
        assert_eq!(layout.threshold, 1);

        apply(&mut layout, BoardAction::Threshold(500));
        assert_eq!(layout.threshold, 10);

        apply(&mut layout, BoardAction::Threshold(5));
        assert_eq!(layout.threshold, 5);
    }

    #[test]
    fn navigation_actions_leave_the_layout_untouched() {
        let mut layout = OverviewLayout::default();
        let before = layout.clone();

        let outcome = apply(&mut layout, BoardAction::Goto("pods/default/api-0".into()));
        assert_eq!(outcome, Outcome::Navigate("pods/default/api-0".into()));
        assert_eq!(layout, before);

        let outcome = apply(&mut layout, BoardAction::OpenKind("problems-all"));
        assert_eq!(outcome, Outcome::OpenKind("problems-all"));
        assert_eq!(layout, before);

        let outcome = apply(&mut layout, BoardAction::ClearNamespaces);
        assert_eq!(outcome, Outcome::ClearNamespaces);
        assert_eq!(layout, before);
    }
}
