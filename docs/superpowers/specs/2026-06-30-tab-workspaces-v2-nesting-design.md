# Tab Workspaces v2 — Two-Level Nesting (Workspace → Group → Tab)

Branch: `feat/tab-workspaces`
Supersedes the model in `2026-06-30-tab-workspaces-design.md` (flat, workspace = TabGroup).

## Why this exists

v1 made a Workspace *be* a `TabGroup` (one flat level, membership via the single
`TabData::group_id`, plus an `ALL` no-filter pill). Testing exposed a collision:
`new_workspace` and `create_new_tab_group` both do `TabGroup::new()` +
`tab_groups.insert()` — same object, same pool — so one object renders as *both*
a workspace pill and an accordion group (`vertical_tabs.rs:1911` filters tabs by
`group_id` for the pill; `:2076` scans the same `group_id` for the accordion).

The user wants a genuine 2-level hierarchy: a Workspace contains its own Groups
and Tabs (the AVENGER/DC scenario below). This requires distinguishing
workspaces from groups and giving a tab two memberships.

### Reference scenario (the acceptance test)

1. In ALL: create 2 tabs, group them → **GROUP AVENGER** (an ALL-level group).
2. Create workspace **WORKSPACE DC**; inside it create **GROUP DC** with 3 tabs.
3. In ALL: see all ungrouped tabs + GROUP AVENGER + GROUP DC (flat aggregate).
4. In WORKSPACE DC: see only GROUP DC and DC's tabs.

## Model (decisions, locked)

**Representation = two id fields on a retained flat `Vec<TabData>` (Model A),
loose storage with sorted/grouped display (Model C).** No tree, no Vec
contiguity dependence. Display grouping happens at render time (extends the
shipped accordion's render-time `group_id` scan).

- **`TabGroup`** (one pool, `app/src/workspace/tab_group.rs`) gains:
  - `is_workspace: bool` — `true` → renders as a workspace pill; `false` → an
    accordion group. Discriminator separating the two concepts.
  - `workspace_id: Option<TabGroupId>` — for a *group* (`is_workspace == false`),
    which workspace it belongs to. `None` = an ALL-level group (e.g. GROUP
    AVENGER). Ignored when `is_workspace == true`.
- **`TabData`** (`app/src/tab.rs`) gains `workspace_id: Option<TabGroupId>`;
  keeps `group_id: Option<TabGroupId>`.
- **Cross-membership invariant:** a tab's `group_id`, when set, must point to a
  group whose `workspace_id == tab.workspace_id`. A tab cannot be in a group
  that belongs to a different workspace. Enforced on every move/assign.
- Vec order is **display order only**; `workspace_id`/`group_id` are labels, not
  position constraints.

## Views & rendering

`app/src/workspace/view/vertical_tabs.rs`.

- **Pill strip:** renders only `TabGroup`s with `is_workspace == true`, in
  canonical order (`ordered_workspace_ids()` filtered to workspaces). `ALL`
  first, then workspace pills, then `+`.
- **Workspace pill active (DC):** drawer shows tabs with `workspace_id == DC`.
  Among them, groups with `workspace_id == DC` render as collapsible accordion
  sections (existing accordion), with DC's ungrouped tabs alongside. The
  filtered-drop remap (v1 T6, `neighbor_global_index`) handles reorder.
- **ALL active:** shows **every** tab; **every** group (any `workspace_id`)
  renders as a flat accordion section — no workspace distinction. Firehose.
- **Empty workspace:** empty filtered list; new tabs created while it's active
  get `workspace_id` set (see Operations) so they appear.

Filtering predicates:
- Pill view DC: `tab.workspace_id == Some(DC)`.
- ALL: no `workspace_id` filter (all tabs); groups render by `group_id` as today.

## Operations & membership rules

**Creation (inherits active context):**
- New tab, workspace DC active → `workspace_id = Some(DC)`, `group_id = None`.
- New tab, ALL active → `workspace_id = None`, `group_id = None`.
- New group, DC active → group `is_workspace=false`, `workspace_id = Some(DC)`.
- New group, ALL active → group `workspace_id = None` (ALL-level).
- New workspace → `is_workspace = true`.
- All new workspaces/groups normalize `pinned=false`, `collapsed=false` at
  creation (carried from v1 — a pinned group reorders to the Vec front).

**Moves (menu-only; drag NEVER changes `workspace_id`):**
- **Move tab → workspace X** (tab context menu): tab `workspace_id = X`,
  **`group_id = None`** (degrouped; lands loose in X). Moving to `None` = move to
  ALL-level.
- **Move group → workspace X** (group kebab menu, new item): the group's
  `workspace_id = X` AND every member tab's `workspace_id = X`; member tabs
  **keep `group_id`** (the whole group relocates intact, still grouped).

**Drag (within the current view only):**
- Pill view: reorder among that workspace's tabs; may change `group_id` (drop
  onto/off an accordion group in the same workspace). Never changes
  `workspace_id`.
- ALL: reorder; may change `group_id` **only to a group with the same
  `workspace_id` as the tab** (preserves the cross-membership invariant);
  **never** changes `workspace_id`. Dropping a tab onto a group from a
  different workspace is rejected (the drag guard checks the would-be group's
  `workspace_id` against the tab's). In practice ALL-level tabs
  (`workspace_id == None`) group with ALL-level groups; DC tabs group with DC
  groups; a DC tab cannot join GROUP AVENGER by drag.
- The v1 ALL drag guard is **repurposed**: from "reject any membership change"
  → "reject any drag that would change a tab's `workspace_id`, OR set
  `group_id` to a group whose `workspace_id` differs from the tab's." Same-
  workspace `group_id` changes via drag remain allowed (accordion grouping).

**Delete workspace (non-destructive):** tabs with `workspace_id == id` →
`workspace_id = None` (fall to ALL); groups with `workspace_id == id` →
`workspace_id = None` (become ALL-level, keep `group_id`). The workspace
`TabGroup` row is removed. If it was the active pill, reset active to ALL
(`None`). Nothing is closed.

**Delete group:** existing behavior — members `group_id = None`, group row
removed.

## Persistence

Schema `crates/persistence/src/schema.rs`; writer/reader `app/src/persistence/sqlite.rs`.

Migrations (one combined migration dir is fine):
- `tab_groups` += `is_workspace BOOLEAN NOT NULL DEFAULT FALSE`
- `tab_groups` += `workspace_id INTEGER NULL REFERENCES tab_groups(id)`
- `tabs` += `workspace_id INTEGER NULL REFERENCES tab_groups(id)`

Both `workspace_id` columns store the active workspace's **DB row id** and follow
the same Uuid↔row-id remap-on-load already in `sqlite.rs` (a fresh `TabGroupId`
is minted per `tab_groups` row on load; resolve `workspace_id` via the existing
`row_id → TabGroupId` map). The v1 `windows.active_tab_group_id` column and its
ordinal round-trip stay unchanged.

`WindowSnapshot`/`TabGroupSnapshot`/`TabSnapshot` (`app/src/app_state.rs`) gain
the matching in-memory fields (`is_workspace`, `workspace_id`).

## Child-tab color override

`app/src/tab.rs` `SelectedTabColor::resolve` today:
`selected_color.resolve(default_directory_color)`.

New rule: a tab's **effective default** is its group's color (when the tab is in
a group and the tab's own `selected_color == Unset`); an explicit
`selected_color` still wins. Resolution order for a grouped tab:
1. tab's explicit `selected_color` (if `Color`/`Cleared`) → use it;
2. else the group's color (if the group has one);
3. else `default_directory_color`.

The existing per-tab color menu item already lets a user set `selected_color`, so
override is reachable today — this change only alters the *default* (inherit
group color) while preserving override. Pass the group color into the row's
color resolution at render (`vertical_tabs.rs` already knows the row's group).

## Feature flag

Stays `FeatureFlag::GroupedTabs` — an evolution of the same feature, not a new
flag. With the flag off, the drawer is today's stock behavior.

## Affected files (anchors)

- `app/src/workspace/tab_group.rs` — `TabGroup` += `is_workspace`, `workspace_id`.
- `app/src/tab.rs` — `TabData` += `workspace_id`; color `resolve` inheritance.
- `app/src/workspace/view.rs` — `new_workspace` vs `create_new_tab_group`
  disambiguation (`is_workspace`), creation inheritance, move-tab / move-group
  actions, repurposed drag guard, delete-workspace fallback, the
  cross-membership invariant.
- `app/src/workspace/view/vertical_tabs.rs` — pill filter (`is_workspace`),
  workspace filter (`workspace_id`), accordion render in pill vs ALL view,
  group kebab "Move group to workspace" item, per-tab color inheritance.
- `app/src/app_state.rs` — snapshot fields.
- `crates/persistence/src/schema.rs`, `migrations/`, `model.rs`,
  `app/src/persistence/sqlite.rs` — three new columns + remap.

## Testing

Unit (`-p warp`, harness has no rendered frame → test logic via helpers, not
`on_tab_drag` end-to-end):
- `new_workspace` sets `is_workspace=true`; `create_new_tab_group` sets `false`
  with `workspace_id` = active workspace.
- create-tab-in-workspace inherits `workspace_id`, `group_id=None`.
- move-tab → workspace X sets `workspace_id=X`, clears `group_id`.
- move-group → workspace X moves group + all members, members keep `group_id`,
  all members' `workspace_id == X`.
- cross-membership invariant: a tab's `group_id` always points to a group with
  the same `workspace_id` (assert after each move).
- delete-workspace: tabs and groups fall to `workspace_id=None`; active resets;
  nothing closed.
- pill filter shows only `is_workspace` groups; workspace view filters by
  `workspace_id`; ALL shows all + all groups.
- color: grouped tab with `Unset` resolves to group color; explicit
  `selected_color` overrides; ungrouped falls to `default_directory_color`.
- persistence round-trip: `is_workspace` + both `workspace_id` columns survive
  save/load via the remap.

Manual (`./script/run --features vertical_tabs --features grouped_tabs`): run the
AVENGER/DC reference scenario end to end; move a tab and a group across
workspaces; recolor a child tab; restart and confirm everything restores.

## Non-goals (YAGNI)

- Groups nested inside groups (still one group level inside a workspace).
- ALL rendered as per-workspace sections (ALL is a flat aggregate — decided).
- Cross-workspace drag (workspace moves are menu-only — decided).
- Per-workspace separate tab-order storage (loose Vec + sorted display).
