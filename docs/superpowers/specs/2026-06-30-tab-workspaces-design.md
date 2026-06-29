# Tab Workspaces — Design

Branch: `feat/tab-workspaces`

## Summary

Add **Workspaces** to the left tab drawer: per-window, named, colored containers
of tabs, selected one-at-a-time via a pill switcher above the search box. An
`ALL` pill shows every tab (today's behavior). Each tab belongs to zero or one
workspace. Built by promoting the existing `TabGroup` concept into the Workspace
concept — not a parallel system.

## Goals

- Create/rename/recolor/delete workspaces, per window.
- A pill switcher strip atop the drawer: `ALL` · ‹workspaces in user order› · `+`.
- Selecting a workspace filters the drawer to that workspace's tabs.
- `ALL` shows all tabs in their global order (current default behavior).
- Assign/unassign a tab to the active workspace.
- Drag-to-reorder works in both `ALL` and inside a workspace, and stays consistent.
- Drawer reopens to the last-selected workspace per window.

## Non-goals (YAGNI)

- Nested groups inside workspaces (one level only).
- Global / cross-window workspaces (per-window only).
- Auto-assignment by working directory / project.
- Separate per-workspace tab ordering (there is one global order — see below).
- Workspace icons/avatars beyond a color.

## Model

- **Workspace** = the existing `TabGroup`
  (`app/src/workspace/tab_group.rs`), promoted to the top-level grouping unit:
  `id`, `name: Option<String>`, `color: SelectedTabColor`, per-window. Existing
  `collapsed` / `pinned` fields are left intact but unused by the switcher.
- **Tab → workspace membership** uses the existing `TabData::group_id`
  (`app/src/tab.rs`) — a tab belongs to 0 or 1 workspace.
- **One global tab order.** `Workspace::tabs` view = the global
  `Workspace.tabs: Vec<TabData>` (`app/src/workspace/view.rs`) filtered to that
  workspace's members. There is no per-workspace order storage.
- **`ALL`** is a pseudo-workspace: not persisted, no row, shows all tabs in the
  global Vec order. Represented in the switcher as a built-in pill, internally as
  "no active workspace" (`active_workspace_id = None`).

### Reorder semantics (one global order)

Because there is a single `tabs: Vec<TabData>` order:

- Reordering inside workspace X moves the dragged tab among X's members; under
  the hood it relocates within the global Vec to sit at the chosen position
  relative to X's members.
- That same move is reflected in `ALL`, since `ALL` renders the same Vec.
- Both views are therefore always consistent — there is nothing to reconcile.

Existing drag/drop infra is reused unchanged: `calculate_updated_tab_index_vertical`
and `move_tab_to_index` (`app/src/workspace/view.rs`). They already operate on the
filtered rendered list, so per-workspace and `ALL` reordering both fall out.

## Persistence (reuse existing SQLite tables)

Schema: `crates/persistence/src/schema.rs`.

- **`tab_groups`** table (id, window_id, name, color, collapsed, pinned) →
  stores workspace definitions. No schema change needed.
- **`tabs.tab_group_id`** → workspace membership. No schema change needed.
- **Active workspace per window** is the one new piece of state. Store the
  active workspace id (nullable; `NULL` = `ALL`) on the existing per-window
  state row (the `windows` row / `WindowSnapshot`), via a single new nullable
  column or the existing window-state blob. Restored on window reopen so the
  drawer returns to the last-selected workspace.

`WindowSnapshot` (`app/src/app_state.rs`) already carries `tab_groups: Vec<TabGroupSnapshot>`
and per-tab `group_id`; extend it with `active_workspace_id: Option<TabGroupId>`.

## UI

Drawer view: `app/src/workspace/view/vertical_tabs.rs`,
search input + control bar: `app/src/workspace/view.rs`.

- **Pill switcher strip** rendered above the "Search tabs…" input:
  `ALL` first, then one pill per workspace in user order, then a `+` pill.
- Active pill is tinted with the workspace `SelectedTabColor`, using the existing
  shared button themes (`app/src/view_components/action_button.rs`). **No new
  `ActionButtonTheme` impls** — per warp-ui-guidelines.
- Click a pill → set `active_workspace_id`; `render_groups()`
  (`vertical_tabs.rs`) filters tabs to that workspace (or no filter for `ALL`).
- Right-click a pill → context menu: **Rename**, **Set color**, **Delete**.
  Delete unassigns its tabs (they revert to appearing only under `ALL`); the
  workspace row is removed.
- `+` pill → create-workspace flow (name + color), reusing the existing
  group-creation path.
- **Assign a tab** to the active workspace via the existing tab context-menu
  "move to group" action, relabeled for workspaces. Assigning while `ALL` is
  active is disabled or no-ops (there is no target workspace).

## Feature flag

Gate the whole feature behind a `FeatureFlag` (see `add-feature-flag` skill).
The existing `FeatureFlag::GroupedTabs` may be reused/superseded — the tech spec
will determine whether to extend that flag or introduce a dedicated
`TabWorkspaces` flag, based on what is cleanest given current `GroupedTabs` usage.

## Affected files (anchors)

- `app/src/workspace/tab_group.rs` — Workspace model (promoted `TabGroup`).
- `app/src/tab.rs` — `TabData::group_id` membership.
- `app/src/workspace/view.rs` — `tabs` Vec, control bar, `render_groups` filter,
  active-workspace state, reorder entry points.
- `app/src/workspace/view/vertical_tabs.rs` — drawer render, pill strip,
  group/tab rendering, search filter.
- `app/src/app_state.rs` — `WindowSnapshot` + `active_workspace_id`.
- `crates/persistence/src/schema.rs` + `app/src/persistence/sqlite.rs` —
  active-workspace persistence (single new nullable field).

## Testing

- Rust unit tests (`rust-unit-tests` skill) for: membership assign/unassign,
  filter logic for a workspace vs `ALL`, delete-workspace-unassigns-tabs,
  active-workspace persistence round-trip.
- Reorder consistency: a unit test asserting that a reorder inside a workspace
  produces the same global Vec mutation observed in `ALL`.
- Manual verification in a local build (`./script/run`): create workspaces,
  assign tabs, switch pills, reorder in both views, restart and confirm the
  drawer reopens to the last-selected workspace.
