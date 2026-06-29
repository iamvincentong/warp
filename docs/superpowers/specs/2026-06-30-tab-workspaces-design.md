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
  each workspace's tabs form a **contiguous block** within it, so a workspace's
  order is just its slice of the global Vec. No separate per-workspace order
  column is needed. Contiguity is preserved by the NEW cross-block drop guard
  (see Reorder semantics) — i.e. by rejecting block-splitting drags, not by any
  inherent flat-Vec property.
- Interleaving a workspace's tabs with non-members in `ALL`. The new drop guard
  rejects such drags (a cross-block drag is not silently reassigned).
- Workspace icons/avatars beyond a color.

## Model

- **Workspace** = the existing `TabGroup`
  (`app/src/workspace/tab_group.rs`), promoted to the top-level grouping unit:
  `id`, `name: Option<String>`, `color: SelectedTabColor`, per-window. The
  existing `collapsed` / `pinned` fields are **live-consumed** by group rendering,
  not inert. Promoting a `TabGroup` to a Workspace **must normalize**
  `pinned = false` and `collapsed = false` at creation/promotion, and the
  switcher never sets them. Rationale: a pinned group reorders to the front of
  the global Vec, which would silently violate the user-defined pill order and
  the contiguous-block model. A unit test asserts a workspace's block placement
  is independent of `pinned`/`collapsed`.
- **Tab → workspace membership** uses the existing `TabData::group_id`
  (`app/src/tab.rs`) — a tab belongs to 0 or 1 workspace.
- **Identity mapping.** In-memory `TabGroupId` is a `Uuid`
  (`tab_group.rs`); the DB columns `tab_groups.id` and `tabs.tab_group_id` are
  `Nullable<Integer>` (`schema.rs:359,374`). The existing persistence layer
  already maps between them for grouped tabs today — the new `active_tab_group_id`
  column reuses that **same** Uuid↔Integer mapping path; no new identity scheme
  is introduced. The implementation must route the active-workspace id through
  the existing group-id (de)serialization, not invent a parallel one.
- **One global tab order with a contiguity invariant.** There is a single
  `Workspace.tabs: Vec<TabData>` (`app/src/workspace/view.rs`). Tabs sharing a
  `group_id` occupy a **contiguous run** in that Vec. Since workspace = group,
  **a workspace's tabs are a contiguous block** of the global Vec. A workspace
  view = that contiguous slice. **Important:** contiguity is enforced for the
  *keyboard* move path only (`can_move_tab`, `view.rs:~13809`, called from
  `move_tab` + context-menu enablement). The **drag** path does *not* call
  `can_move_tab` — see Reorder semantics for what this costs us.
- **`ALL`** is a pseudo-workspace: not persisted, no row, shows all tabs in the
  global Vec order — each workspace appearing as its contiguous block, with
  blocks of different workspaces (and unassigned tabs) between them. Represented
  in the switcher as a built-in pill, internally as "no active workspace"
  (`active_workspace_id = None`).

### Reorder semantics (and the NEW code it requires)

Reality check against the drag path (verified in code): the `DropTab` handler
(`view.rs:~28160-28199`) does **not** consult `can_move_tab`. Dragging a tab
over a foreign group calls `assign_tab_to_group` (`view.rs:28169`) and hops it
into that block — i.e. **today, a cross-block drag silently reassigns workspace
membership.** Drop index is computed by `calculate_updated_tab_index_vertical`
(`view.rs:28357`) / `insertion_group` (`view.rs:~28432`) using *rendered group
geometry* on the **unfiltered** global `self.tabs`. This drives two NEW work
items; the earlier "reuse unchanged, no new logic" claim was wrong.

- **Inside workspace X (drawer filtered to one pill):** dragging reorders tabs
  within X's contiguous block. This needs **new filtered-drop logic**: because
  the drawer renders only X's members, `insertion_group` /
  `refine_hovered_tab_index` / `calculate_updated_tab_index_vertical` lack the
  geometry of non-rendered groups, so a naive reuse drops at a block boundary
  silently no-op. Fix: when a workspace pill is active, compute the drop index
  over a filtered view of only the active workspace's rendered members (or remap
  rendered-row indices back to global-Vec indices). This is a planned new code
  path, not a reuse.
- **In `ALL` (strict, per decision):** a workspace member may be reordered
  *within its own block*. A drag that would move it outside its block is
  **blocked by a NEW guard** in the `DropTab` path that rejects the drop when the
  resolved insertion group differs from the dragged tab's `group_id`
  (`expanded_target_group != source_group`). We do **not** rely on
  `can_move_tab` (it isn't on the drag path) and we do **not** accept the
  current auto-reassign behavior. Cross-workspace moves happen only via the
  explicit assign action (see UI), never via drag.
- **Consistency** then holds: both views render the same Vec, and the new guard
  + filtered-drop logic ensure neither view can produce an ordering the other
  can't. Contiguity is preserved by *rejecting* cross-block drags, matching
  Goal G1 ("cannot be dragged outside that block").

Reused unchanged: `move_tab_to_index` (`view.rs:7508`) for the within-block move.
**New code required:** (a) filtered drop-index resolution for the
workspace-filtered drawer; (b) a cross-block drop guard in the `DropTab` handler.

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
(the in-memory `active_workspace_id`; `None` = `ALL`), serialized through the
existing group-id Uuid↔Integer mapping noted in the Model section.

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
  Delete: (1) unassign its tabs — set their `group_id = None`, so they become
  ungrouped and appear only under `ALL` (the contiguity invariant only constrains
  tabs that share a `group_id`, so ungrouped tabs need no contiguous run and
  their Vec positions stay valid); (2) remove the `tab_groups` row; (3) **if the
  deleted workspace was the window's `active_tab_group_id`, reset it to `NULL`
  (ALL)** — otherwise the drawer would point at a dead group on next render.
- `+` pill → create-workspace flow (name + color), reusing the existing
  group-creation path.
- **Assign a tab** to the active workspace via the existing tab context-menu
  "move to group" action, relabeled for workspaces. With `ALL` active there is
  no target workspace, so the action presents the full workspace list as a
  submenu (pick a target); it is never a no-op.

## Feature flag

The feature is built entirely on `GroupedTabs` infrastructure, which is gated by
`FeatureFlag::GroupedTabs` at **61 references across `app/src` and `crates`**
(`app/src/workspace/view/tab_grouping.rs` and callers). A separate flag would
require additionally gating that large surface and risks inconsistent states
(grouping on, workspaces off, or vice versa). The large count *strengthens* the
case against a second flag — 61 sites is too many to double-gate cleanly.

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
  delete-resets-active-to-`ALL` when the deleted workspace was active,
  promotion normalizes `pinned`/`collapsed` to false, active-workspace
  persistence round-trip (incl. the Uuid↔Integer mapping).
- Cross-block drop guard: a unit test asserting a drag in `ALL` whose resolved
  insertion group differs from the dragged tab's `group_id` is **rejected**
  (membership unchanged, contiguity preserved).
- Filtered-drop resolution: a unit test that a within-workspace reorder, with the
  drawer filtered to one pill, computes the correct global-Vec index (does not
  no-op at a block boundary).
- Manual verification in a local build (`./script/run`): create workspaces,
  assign tabs, switch pills, reorder in both views, restart and confirm the
  drawer reopens to the last-selected workspace.
