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
  column is needed. Contiguity is preserved on the **drag** path by the NEW
  guard (see Reorder semantics) and on the **keyboard** path by the existing
  `can_move_tab` — not by any inherent flat-Vec property. Both remain.
- Interleaving a workspace's tabs with non-members in `ALL`. The new drag guard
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
  (`tab_group.rs`); in the DB, `tab_groups.id` is `Integer` (non-null PK,
  `schema.rs:359`) and `tabs.tab_group_id` is `Nullable<Integer>`
  (`schema.rs:374`). The new `active_tab_group_id` `windows` column is
  `Nullable<Integer>` referencing `tab_groups.id`. Because DB row ids are minted
  fresh on load, the *in-memory* active workspace is carried across restart as a
  **group ordinal**, not a Uuid — see Persistence for the ordinal round-trip.
- **One global tab order with a contiguity invariant.** There is a single
  `Workspace.tabs: Vec<TabData>` (`app/src/workspace/view.rs`). Tabs sharing a
  `group_id` occupy a **contiguous run** in that Vec. Since workspace = group,
  **a workspace's tabs are a contiguous block** of the global Vec. A workspace
  view = that contiguous slice. **Important:** contiguity is enforced for the
  *keyboard* move path by `can_move_tab` (`view.rs:13809`, called from
  `move_tab` + context-menu enablement), and on the **drag** path by the new
  cross-group guard — the drag path does *not* call `can_move_tab` (see Reorder
  semantics).
- **`ALL`** is a pseudo-workspace: not persisted, no row, shows all tabs in the
  global Vec order — each workspace appearing as its contiguous block, with
  blocks of different workspaces (and unassigned tabs) between them. Represented
  in the switcher as a built-in pill, internally as "no active workspace"
  (`active_workspace_id = None`).

### Reorder semantics (and the NEW code it requires)

Reality check against the drag path (verified in code): the drag logic lives in
`fn on_tab_drag` (`view.rs:27889`) — **not** the `DropTab` action arm
(`view.rs:24639`, which only clears detached/pinned state and handles
cross-window). `on_tab_drag` does **not** consult `can_move_tab`. It captures
`source_group` (`~28126`) and computes `expanded_target` (`~28129`); the branch
at `view.rs:28142` (`if expanded_target != source_group`) currently calls
`assign_tab_to_group` (`28169`) and hops the tab into that block — i.e. **today, a
cross-block drag silently reassigns workspace membership.** Drop index is computed
by `calculate_updated_tab_index_vertical` (`view.rs:28357`) /
`refine_hovered_tab_index` (`28398`) / `insertion_group` (`28432`) using
*rendered group geometry* over the **unfiltered** global `self.tabs`. This drives
the two work items below; the earlier "reuse unchanged, no new logic" claim was
wrong.

The two work items below are specified as **invariants + a test matrix**, not a
hand-written predicate. `on_tab_drag` already services several legitimate
behaviors (ungrouped tab joins a group by dragging over it; pinned-into-pinned
relocation; the `28142` cross-group branch; the `~28195` fallthrough swap; empty
group prune at `prune_empty_tab_group`/`view.rs:7498`). The guard must add exactly
one new prohibition without disturbing those — so the contract is stated as the
invariant the implementation and tests must enforce, with branch surgery left to
implementation.

- **Inside workspace X (drawer filtered to one pill) — filtered-drop remap.**
  The drawer renders only X's members, so the drag drop-index path
  (`calculate_updated_tab_index_vertical` `~28196` → the `self.tabs.swap`
  at `~28232`) resolves against rendered rows that don't line up with global
  `self.tabs` indices. Fix: **reuse the existing `visible_tabs:
  Vec<(global_index, …)>` pattern** (already built for search filtering at
  `vertical_tabs.rs:1776`) to map the hovered rendered row back to its global
  `self.tabs` index before the swap. Intercept the *drag* path
  (`calculate_updated_tab_index_vertical`), **not** `move_tab_to_index` (`7508`),
  which is the keyboard path. No new data structure — extend the existing
  global-index map.

- **In `ALL` (strict, per decision) — new drag prohibition (invariant, not a
  literal predicate).** Reorders within a workspace member's own block are
  allowed; a drag that would change the member's `group_id` is rejected
  (early-return, membership unchanged). Concretely the implementation must, while
  `ALL` is active (`active_workspace_id.is_none()`), **reject any drag outcome
  whose result would change the dragged tab's `group_id`** — covering both the
  `28142` cross-group branch *and* the `~28195` fallthrough swap past a
  foreign-group / ungrouped neighbor. It must **preserve** every behavior that
  does *not* change a workspace tab's membership, namely: an ungrouped source
  (`source_group.is_none()`) dragging into a group; a pinned-into-pinned
  relocation; and pure within-block reordering. Note the trap the previous draft
  fell into: because workspaces are `pinned=false`, a member dragged into the
  ungrouped gap hits `expanded_target.is_none()` and the *unchanged* body
  unassigns it (and may prune the now-empty group) — so the prohibition is
  defined by the **outcome** (group_id changed?), not by `expanded_target.is_some()`.
  We do not rely on `can_move_tab` (not on the drag path). Cross-workspace moves
  happen only via the explicit assign action (see UI). If membership *is* changed
  by any future code path, the `active_tab_group_id`-reset-on-prune rule (see
  Delete, UI) must also fire.

- **Consistency** then holds: both views render the same Vec; the prohibition +
  remap ensure neither view produces an ordering the other can't. Contiguity is
  preserved on the **drag** path by this prohibition and on the **keyboard** path
  by the existing `can_move_tab` (`view.rs:13809`) — both remain.

**Guard test matrix** (the contract; see Testing): with `ALL` active, for a tab
whose `source_group` is an unpinned workspace — dragging into another workspace's
block, into the ungrouped gap, or swapping past a foreign neighbor all **reject**
(membership unchanged). For an **ungrouped** source dragged onto a group →
**allowed** (joins it, today's behavior). Pinned-into-pinned relocation →
**allowed**. Pure within-block reorder → **allowed**. Last-member-into-gap →
**rejected** (so no accidental group prune).

## Persistence

Schema: `crates/persistence/src/schema.rs`. **One schema migration is required**
(the new `active_tab_group_id` column, below). Workspace definitions and
membership reuse existing tables/columns — no *schema* change — though promotion
does *write* the existing `pinned`/`collapsed` columns (see below).

- **`tab_groups`** table (id, window_id, name, color, collapsed, pinned) →
  stores workspace definitions. Schema unchanged, but promotion **persists
  `pinned = false` / `collapsed = false`** to these existing columns (see Model);
  a round-trip test asserts a promoted workspace stays `pinned = false` after
  reload.
- **`tabs.tab_group_id`** → workspace membership. Reused as-is; no change.
- **Active workspace per window** is the one piece of genuinely new state, and
  it **requires a schema migration**: add a nullable `active_tab_group_id`
  column to the `windows` table (`NULL` = `ALL`). Decision: use a real column
  (diesel migration + `schema.rs` regen) rather than packing into a window-state
  blob, for queryability and to match how `tab_group_id` is already a column.
  Restored on window reopen so the drawer returns to the last-selected workspace.

`WindowSnapshot` (`app/src/app_state.rs`) already carries `tab_groups: Vec<TabGroupSnapshot>`
and per-tab `group_id`; extend it with `active_workspace_ordinal: Option<usize>`
(`None` = `ALL`). **Why an ordinal, not a `TabGroupId`:** the load path
(`sqlite.rs`) mints a *fresh* `TabGroupId` per `tab_groups` row on every load
(`TabGroupId::new()`), so a `Uuid` is not stable across restarts and cannot be
persisted directly. Instead persist the active workspace's **index into the
canonically-ordered `tab_groups`** (order = by first-member index in `self.tabs`).
The DB `windows.active_tab_group_id` column stores the resolved row id at write
time (set via UPDATE-after-insert, since the window row predates the tab_groups
rows); on load the row id is converted back to its ordinal, then to the freshly
minted `TabGroupId`. This supersedes any earlier "reuse the Uuid↔Integer mapping
as `Option<TabGroupId>`" framing.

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
- Drag prohibition matrix (with `ALL` active), one assertion per row of the
  Reorder "Guard test matrix":
  - unpinned-workspace member → another workspace's block: **rejected**.
  - unpinned-workspace member → ungrouped gap: **rejected** (group_id retained;
    group not pruned). *(This is the case the prior draft missed.)*
  - unpinned-workspace member → swap past a foreign-group/ungrouped neighbor:
    **rejected**.
  - ungrouped source dragged onto a group: **allowed** (joins it).
  - pinned-into-pinned relocation: **allowed**.
  - pure within-block reorder: **allowed**.
- Filtered-drop resolution: a unit test that a within-workspace reorder, with the
  drawer filtered to one pill, computes the correct global-Vec index (does not
  no-op at a block boundary).
- Manual verification in a local build (`./script/run`): create workspaces,
  assign tabs, switch pills, reorder in both views, restart and confirm the
  drawer reopens to the last-selected workspace.
