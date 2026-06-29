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
- Drag-to-reorder works inside a workspace (reorders that workspace's tabs).
  In `ALL`, a tab can be reordered within its own workspace's contiguous block;
  it cannot be dragged outside that block (see Reorder semantics).
- Drawer reopens to the last-selected workspace per window.

## Non-goals (YAGNI)

- Nested groups inside workspaces (one level only).
- Global / cross-window workspaces (per-window only).
- Auto-assignment by working directory / project.
- Separate per-workspace ordering storage. There is one global `Vec<TabData>`;
  each workspace's tabs form a **contiguous block** within it (enforced by
  existing group infra — see Reorder semantics), so a workspace's order is just
  its slice of the global Vec. No separate per-workspace order column is needed.
- Interleaving a workspace's tabs with non-members in `ALL` (the contiguity
  invariant forbids it).
- Workspace icons/avatars beyond a color.

## Model

- **Workspace** = the existing `TabGroup`
  (`app/src/workspace/tab_group.rs`), promoted to the top-level grouping unit:
  `id`, `name: Option<String>`, `color: SelectedTabColor`, per-window. Existing
  `collapsed` / `pinned` fields are left intact but unused by the switcher.
- **Tab → workspace membership** uses the existing `TabData::group_id`
  (`app/src/tab.rs`) — a tab belongs to 0 or 1 workspace.
- **One global tab order with a contiguity invariant.** There is a single
  `Workspace.tabs: Vec<TabData>` (`app/src/workspace/view.rs`). Tabs sharing a
  `group_id` already occupy a **contiguous run** in that Vec, and the existing
  `can_move_tab` (`app/src/workspace/view.rs:~13809`) forbids a move that would
  cross a group boundary. Since workspace = group, **a workspace's tabs are a
  contiguous block** of the global Vec. A workspace view = that contiguous slice.
- **`ALL`** is a pseudo-workspace: not persisted, no row, shows all tabs in the
  global Vec order — with each workspace appearing as its contiguous block,
  interleaved blocks of different workspaces (and unassigned tabs) between them.
  Represented in the switcher as a built-in pill, internally as "no active
  workspace" (`active_workspace_id = None`).

### Reorder semantics (contiguous blocks, not a flat Vec)

The earlier "free reorder, consistency for free" framing was wrong: the global
Vec is **not** constraint-free. `can_move_tab` enforces group contiguity, so:

- **Inside workspace X:** dragging reorders tabs within X's contiguous block.
  This is exactly the existing intra-group reorder — fully supported, no new
  logic. The drawer is filtered to X, so only X's members are drop targets.
- **In `ALL`:** a workspace member can be reordered *within its own block*. A
  drag that would move it outside its block (interleaving it among non-members,
  splitting the run) is **blocked** by `can_move_tab` — the same restriction the
  horizontal tab bar already applies. This is a constraint to honor, not a bug.
- **Consistency** therefore holds by construction: both views render the same
  Vec, and neither can produce an ordering the other can't — because contiguity
  is enforced in one place (`can_move_tab`) for both.
- Moving a tab *between* workspaces is a membership change (set `group_id`), not
  a free reorder; the existing "move to group" path relocates it into the target
  block. Out of scope for drag-reorder; handled via assign (see UI).

Existing drag/drop infra is reused unchanged: `calculate_updated_tab_index_vertical`,
`move_tab_to_index`, and `can_move_tab` (`app/src/workspace/view.rs`). They already
enforce contiguity, so per-workspace and `ALL` reorder both fall out correctly.

## Persistence

Schema: `crates/persistence/src/schema.rs`. **One schema migration is required**
(for active-workspace, below); workspace definitions and membership reuse
existing columns unchanged.

- **`tab_groups`** table (id, window_id, name, color, collapsed, pinned) →
  stores workspace definitions. Reused as-is; no change.
- **`tabs.tab_group_id`** → workspace membership. Reused as-is; no change.
- **Active workspace per window** is the one piece of genuinely new state, and
  it **requires a schema migration**: add a nullable `active_tab_group_id`
  column to the `windows` table (`NULL` = `ALL`). Decision: use a real column
  (diesel migration + `schema.rs` regen) rather than packing into a window-state
  blob, for queryability and to match how `tab_group_id` is already a column.
  Restored on window reopen so the drawer returns to the last-selected workspace.

`WindowSnapshot` (`app/src/app_state.rs`) already carries `tab_groups: Vec<TabGroupSnapshot>`
and per-tab `group_id`; extend it with `active_tab_group_id: Option<TabGroupId>`
(the in-memory `active_workspace_id`; `None` = `ALL`).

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
  "move to group" action, relabeled for workspaces. With `ALL` active there is
  no target workspace, so the action presents the full workspace list as a
  submenu (pick a target); it is never a no-op.

## Feature flag

The feature is built entirely on `GroupedTabs` infrastructure, which is gated by
`FeatureFlag::GroupedTabs` at ~15 `is_enabled()` call sites
(`app/src/workspace/view/tab_grouping.rs` and callers). A separate flag would
require double-gating every one of those sites and risk inconsistent states
(grouping on, workspaces off, or vice versa).

**Decision: extend `FeatureFlag::GroupedTabs` rather than add a new flag.**
Workspaces are the user-facing surface of the grouping infra; they ship as part
of enabling grouped tabs. The pill switcher and active-workspace UI live behind
the *same* `GroupedTabs` gate, so there is exactly one flag and no double-gating.
If product later wants workspaces gated independently of raw grouping, that is a
separate follow-up — not assumed here.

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
