# Tab Workspaces Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add per-window, named, colored Workspaces to the left tab drawer — a pill switcher (`ALL` + one pill per workspace + `+`) that filters the tab list, built by promoting the existing `TabGroup` into the top-level grouping unit.

**Architecture:** A Workspace *is* a `TabGroup` (no parallel model). Membership = `TabData::group_id`. One global `Vec<TabData>`; a workspace's tabs are a contiguous block. New state: an in-memory `active_workspace_id: Option<TabGroupId>` on `Workspace`, persisted per-window via a new nullable `windows.active_tab_group_id` column. The drag handler gains one outcome-based guard (reject drags that would change a workspace member's `group_id` while `ALL` is active) and a filtered-drop remap for the per-pill view.

**Tech Stack:** Rust, diesel + SQLite (`crates/persistence`), Warp's GPUI-style view layer (`app/src/workspace`).

## Global Constraints

- Feature gate: extend **`FeatureFlag::GroupedTabs`** — no new flag. All new UI/behavior lives behind existing `FeatureFlag::GroupedTabs.is_enabled()` checks.
- **No new `ActionButtonTheme` impls** — reuse existing shared button themes (`app/src/view_components/action_button.rs`) per warp-ui-guidelines.
- Promotion to a Workspace **must normalize `pinned = false` and `collapsed = false`** (a pinned group reorders to the front of the Vec, breaking pill order + the contiguous-block model).
- `TabGroupId` is `pub struct TabGroupId(pub Uuid)` in memory but DB ids are `i32`, **minted fresh on every load** (`TabGroupId::new()` per row in `sqlite.rs`). Never persist a `TabGroupId`'s Uuid — persist by the stable per-window **group ordinal** (index into `WindowSnapshot::tab_groups`).
- Run tests with the repo's `cargo` (see `fix-errors` / `rust-unit-tests` skills). Commit after every green step.

---

## File Structure

| File | Responsibility | Tasks |
|------|----------------|-------|
| `crates/persistence/migrations/2026-06-30-000000_add_active_tab_group_to_windows/{up,down}.sql` | New nullable `windows.active_tab_group_id` column | T1 |
| `crates/persistence/src/schema.rs` | Regen `windows` table to include the column | T1 |
| `crates/persistence/src/model.rs` | `Window`/`NewWindow` model gains `active_tab_group_id: Option<i32>` | T1 |
| `app/src/app_state.rs` | `WindowSnapshot.active_workspace_ordinal: Option<usize>` | T2 |
| `app/src/persistence/sqlite.rs` | Write/read the ordinal ↔ column, resolve to `TabGroupId` on load | T2 |
| `app/src/workspace/view.rs` | `active_workspace_id` field + accessors; promotion normalization; drag guard; filtered-drop remap; delete-resets-active | T3, T4, T6, T7 |
| `app/src/workspace/view/vertical_tabs.rs` | Pill switcher strip; filter `render_groups`; filtered `visible_tabs` | T5, T6 |

Dependency order: T1 → T2 → T3 → (T4 guard, T5 pill UI, T6 filter+remap, T7 delete) — T4–T7 each depend on T3 but are independent of each other.

---

## Task 1: Add `windows.active_tab_group_id` column + diesel plumbing

**Files:**
- Create: `crates/persistence/migrations/2026-06-30-000000_add_active_tab_group_to_windows/up.sql`
- Create: `crates/persistence/migrations/2026-06-30-000000_add_active_tab_group_to_windows/down.sql`
- Modify: `crates/persistence/src/schema.rs:438-456` (windows table)
- Modify: `crates/persistence/src/model.rs` (Window queryable + NewWindow insertable structs)

**Interfaces:**
- Produces: `windows.active_tab_group_id -> Nullable<Integer>` column; `Window.active_tab_group_id: Option<i32>`; `NewWindow.active_tab_group_id: Option<i32>`.

> Note: the column stores the DB row id of the active tab_group (an `i32`), matching how `tabs.tab_group_id` already references `tab_groups.id`. `NULL` = `ALL`. The in-memory ↔ DB resolution is T2's job.

- [ ] **Step 1: Write the migration up/down SQL**

`up.sql`:
```sql
ALTER TABLE windows ADD COLUMN active_tab_group_id INTEGER REFERENCES tab_groups(id);
```

`down.sql`:
```sql
ALTER TABLE windows DROP COLUMN active_tab_group_id;
```

- [ ] **Step 2: Regenerate / hand-edit `schema.rs` windows table**

In `crates/persistence/src/schema.rs`, add the column to the `windows!` table (after `vertical_tabs_panel_open`):
```rust
diesel::table! {
    windows (id) {
        id -> Integer,
        active_tab_index -> Integer,
        // ... existing columns unchanged ...
        left_panel_open -> Nullable<Bool>,
        vertical_tabs_panel_open -> Nullable<Bool>,
        active_tab_group_id -> Nullable<Integer>,
    }
}
```

- [ ] **Step 3: Add the field to the `Window` and `NewWindow` model structs**

In `crates/persistence/src/model.rs`, locate the `Window` (Queryable) and `NewWindow` (Insertable) structs for the `windows` table and add, as the last field of each (column order must match `schema.rs`):
```rust
    pub active_tab_group_id: Option<i32>,
```

- [ ] **Step 4: Build to verify schema/model compile**

Run: `cargo build -p persistence`
Expected: compiles. If `Window`/`NewWindow` are constructed anywhere with positional fields, the compiler will flag them — add `active_tab_group_id: None` at those sites.

- [ ] **Step 5: Commit**
```bash
git add crates/persistence/migrations crates/persistence/src/schema.rs crates/persistence/src/model.rs
git commit -m "feat(persistence): add windows.active_tab_group_id column"
```

---

## Task 2: Persist/restore active workspace as a stable group ordinal

The DB row id is not stable across loads (fresh `TabGroupId` minted per row). So `WindowSnapshot` carries a **group ordinal** (index into `tab_groups`), and `sqlite.rs` converts ordinal ↔ row id on write/read.

**Files:**
- Modify: `app/src/app_state.rs:44-63` (WindowSnapshot)
- Modify: `app/src/persistence/sqlite.rs` (write ~934-966; read ~2435-2510)
- Test: `app/src/persistence/sqlite.rs` (a `#[cfg(test)]` round-trip test, colocated per repo convention)

**Interfaces:**
- Consumes: `Window.active_tab_group_id: Option<i32>` (T1).
- Produces: `WindowSnapshot.active_workspace_ordinal: Option<usize>` — index into `WindowSnapshot::tab_groups`, or `None` for `ALL`. On load, T3 resolves this ordinal to a live `TabGroupId`.

- [ ] **Step 1: Add the field to `WindowSnapshot`**

In `app/src/app_state.rs`, add to `WindowSnapshot` (after `tab_groups`):
```rust
    /// Index into `tab_groups` of the active workspace pill, or `None` for ALL.
    /// Ordinal (not id) because tab_group row ids are not stable across loads.
    pub active_workspace_ordinal: Option<usize>,
```
Fix every `WindowSnapshot { .. }` literal to set `active_workspace_ordinal: None` (compiler will list them).

- [ ] **Step 2: Write a failing round-trip test**

Add to `app/src/persistence/sqlite.rs` tests (follow the existing tab_groups persistence test pattern in this file):
```rust
#[test]
fn active_workspace_ordinal_round_trips() {
    // Build a WindowSnapshot with 2 tab groups, active = ordinal 1.
    let snapshot = window_snapshot_with_two_groups(/* active */ Some(1));
    let conn = &mut test_conn();
    persist_window(conn, &snapshot).unwrap();
    let loaded = load_windows(conn).unwrap().remove(0);
    assert_eq!(loaded.active_workspace_ordinal, Some(1));
    // ALL (None) also round-trips.
    let snapshot_all = window_snapshot_with_two_groups(None);
    // ... persist + load ... assert_eq!(loaded_all.active_workspace_ordinal, None);
}
```
> Use the helper/function names that already exist in this test module for building snapshots and persisting/loading (mirror the nearest existing test). If none exist, construct `WindowSnapshot` inline and call the same persist/load entry points the surrounding tests use.

- [ ] **Step 3: Run the test to verify it fails**

Run: `cargo test -p app active_workspace_ordinal_round_trips`
Expected: FAIL (field/logic not wired).

- [ ] **Step 4: Write on persist (UPDATE-after-insert — order matters)**

Important ordering constraint in `sqlite.rs`: the `windows` row is **inserted first** (~896-917), *before* the `tab_groups` rows exist (they need `window_id`). So `active_tab_group_id` **cannot** be set on the initial `NewWindow` value — the target row id isn't known yet. Set `active_tab_group_id: None` on the `NewWindow` at insert time, then **UPDATE the window row after** `tab_group_row_ids` is built (~936-966):
```rust
// After tab_groups are inserted and tab_group_row_ids is populated:
let resolved_active: Option<i32> = window
    .active_workspace_ordinal
    .and_then(|ord| window.tab_groups.get(ord))
    .and_then(|group| tab_group_row_ids.get(&group.id).copied());
if let Some(active_id) = resolved_active {
    use schema::windows::dsl as w;
    diesel::update(w::windows.filter(w::id.eq(window_id)))
        .set(w::active_tab_group_id.eq(active_id))
        .execute(conn)?;
}
// (No UPDATE needed for the None/ALL case — the column defaults to NULL.)
```

- [ ] **Step 5: Read on load**

In the window-load path (~2435-2510), after `tab_groups_snapshots` is built in row order, convert the loaded `Window.active_tab_group_id` (row id) back to its ordinal:
```rust
let active_workspace_ordinal: Option<usize> = db_window
    .active_tab_group_id
    .and_then(|row_id| {
        tab_groups_for_window
            .iter()
            .position(|g| g.id == row_id)
    });
```
Set `active_workspace_ordinal` on the constructed `WindowSnapshot`.

- [ ] **Step 6: Run the test to verify it passes**

Run: `cargo test -p app active_workspace_ordinal_round_trips`
Expected: PASS.

- [ ] **Step 7: Commit**
```bash
git add app/src/app_state.rs app/src/persistence/sqlite.rs
git commit -m "feat: persist active workspace as stable group ordinal"
```

---

## Task 3: `active_workspace_id` state on `Workspace` + snapshot wiring + promotion normalization

**Files:**
- Modify: `app/src/workspace/view.rs:991-1003` (Workspace struct; add field) and the snapshot save/restore methods
- Test: `app/src/workspace/view.rs` (`#[cfg(test)]` colocated)

**Interfaces:**
- Consumes: `WindowSnapshot.active_workspace_ordinal` (T2).
- Produces:
  - `Workspace.active_workspace_id: Option<TabGroupId>` (private field)
  - `pub(crate) fn active_workspace_id(&self) -> Option<TabGroupId>`
  - `pub(crate) fn set_active_workspace_id(&mut self, id: Option<TabGroupId>, ctx: &mut ViewContext<Self>)`
  - `fn new_workspace(&mut self, ctx: &mut ViewContext<Self>) -> TabGroupId` — creates a normalized (`pinned=false`, `collapsed=false`) `TabGroup`, inserts into `self.tab_groups`, returns its id.

- [ ] **Step 1: Add the field**

In `Workspace` (view.rs ~991), after the `tab_groups` field:
```rust
    /// Active workspace pill in the vertical-tabs drawer; `None` = ALL.
    active_workspace_id: Option<TabGroupId>,
```
Set `active_workspace_id: None` in the `Workspace` constructor(s) (compiler will point to them).

- [ ] **Step 2: Write a failing test for promotion normalization**

```rust
#[test]
fn new_workspace_is_unpinned_and_expanded() {
    let mut ws = test_workspace();
    let id = ws.new_workspace(&mut ctx);
    let group = ws.tab_groups.get(&id).unwrap();
    assert!(!group.pinned, "workspace must not be pinned");
    assert!(!group.collapsed, "workspace must not be collapsed");
}
```
> Reuse whatever `test_workspace()` / ctx harness the existing view.rs tests use; if grouped-tab tests already exist in this file, mirror their setup.

- [ ] **Step 3: Run to verify it fails**

Run: `cargo test -p app new_workspace_is_unpinned_and_expanded`
Expected: FAIL (`new_workspace` undefined).

- [ ] **Step 4: Implement accessors + `new_workspace`**

```rust
pub(crate) fn active_workspace_id(&self) -> Option<TabGroupId> {
    self.active_workspace_id
}

pub(crate) fn set_active_workspace_id(
    &mut self,
    id: Option<TabGroupId>,
    ctx: &mut ViewContext<Self>,
) {
    self.active_workspace_id = id;
    ctx.notify();
}

fn new_workspace(&mut self, ctx: &mut ViewContext<Self>) -> TabGroupId {
    let group = TabGroup::new(); // pinned=false, collapsed=false by construction
    let id = group.id;
    self.tab_groups.insert(id, group);
    ctx.notify();
    id
}
```

- [ ] **Step 5: Run to verify it passes**

Run: `cargo test -p app new_workspace_is_unpinned_and_expanded`
Expected: PASS.

- [ ] **Step 6: Wire snapshot save/restore**

**Single canonical ordering (critical):** the ordinal, the `tab_groups: Vec<TabGroupSnapshot>` order, and the pill/block order (T5/T6) must ALL be the same sequence — `tab_groups` sorted by each group's **first-member index in `self.tabs`** (ungrouped/empty groups last). Define one helper and use it everywhere:
```rust
/// Workspace ids in canonical (block / pill / snapshot) order: by first-member
/// index in self.tabs. Empty groups sort to the end by insertion-stable order.
fn ordered_workspace_ids(&self) -> Vec<TabGroupId> {
    let mut ids: Vec<TabGroupId> = self.tab_groups.keys().copied().collect();
    ids.sort_by_key(|gid| {
        self.tabs.iter().position(|t| t.group_id == Some(*gid)).unwrap_or(usize::MAX)
    });
    ids
}
```
Build the snapshot `tab_groups` Vec by mapping `ordered_workspace_ids()`, and set:
```rust
let ordered = self.ordered_workspace_ids();
// ... tab_groups: ordered.iter().map(|gid| snapshot_for(*gid)).collect() ...
active_workspace_ordinal: self.active_workspace_id
    .and_then(|active| ordered.iter().position(|gid| *gid == active)),
```

In the restore method (snapshot → Workspace), after `tab_groups` are reconstructed:
```rust
self.active_workspace_id = snapshot
    .active_workspace_ordinal
    .and_then(|ord| restored_group_ids.get(ord).copied());
```
where `restored_group_ids` is the id sequence in the same order as `snapshot.tab_groups`.

- [ ] **Step 7: Write + run a save/restore test**

```rust
#[test]
fn active_workspace_survives_snapshot_round_trip() {
    let mut ws = test_workspace();
    let id = ws.new_workspace(&mut ctx);
    ws.set_active_workspace_id(Some(id), &mut ctx);
    let snap = ws.to_window_snapshot(/* args */);
    let mut ws2 = test_workspace();
    ws2.restore_from_snapshot(snap, /* args */);
    let restored = ws2.active_workspace_id();
    assert!(restored.is_some(), "active workspace restored");
    assert!(
        ws2.tab_groups.contains_key(&restored.unwrap()),
        "restored active id points at a live group"
    );
}
```
> Use the real snapshot-build and restore method names from this file (the agent will see them when editing Step 6). Assert `active_workspace_id().is_some()` and that it points at a group present in `ws2.tab_groups`.

Run: `cargo test -p app active_workspace_survives_snapshot_round_trip` → PASS.

- [ ] **Step 8: Commit**
```bash
git add app/src/workspace/view.rs
git commit -m "feat: active_workspace_id state, accessors, normalized workspace creation, snapshot wiring"
```

---

## Task 4: Drag guard — reject cross-membership drags while `ALL` is active

Implements the spec's outcome-based prohibition in `on_tab_drag` (view.rs ~27889). The guard fires only when `active_workspace_id.is_none()` (ALL view). It must reject any drag whose outcome would change a **workspace member's** `group_id`, while preserving: ungrouped-source-joins-group, pinned-into-pinned, and pure within-block reorder.

**Files:**
- Modify: `app/src/workspace/view.rs` — `on_tab_drag` body at the two mutation points: the membership branch (~28142, before `assign_tab_to_group` at 28169) and the swap fallthrough (~28195, before `self.tabs.swap` at 28231).
- Test: `app/src/workspace/view.rs` (`#[cfg(test)]`).

**Interfaces:**
- Consumes: `active_workspace_id()` (T3); existing `source_group`, `expanded_target`, `was_pinned` locals in `on_tab_drag`.
- Produces: a private helper
  `fn ws_drag_rejected(&self, source_group: Option<TabGroupId>, would_change_membership: bool) -> bool`.

- [ ] **Step 1: Write failing tests — the guard matrix**

Add tests asserting drag outcomes with `ALL` active (`active_workspace_id == None`). Set up `self.tabs` with: workspace A = unpinned group (2 members), an ungrouped tab, workspace B = another unpinned group.
```rust
#[test]
fn all_view_rejects_member_into_other_workspace() {
    let mut ws = ws_with_two_workspaces_and_gap(); // ALL active
    let before = ws.tabs[A0].group_id;
    ws.on_tab_drag(A0, rect_over(B_BLOCK), &mut ctx);
    assert_eq!(ws.tabs.iter().find(|t| /* the dragged tab */).unwrap().group_id, before,
        "membership must be unchanged");
}
#[test]
fn all_view_rejects_member_into_ungrouped_gap() {
    let mut ws = ws_with_two_workspaces_and_gap();
    ws.on_tab_drag(A0, rect_over(GAP), &mut ctx);
    assert!(ws.tabs[/*dragged*/].group_id.is_some(), "must keep group_id");
    assert!(ws.tab_groups.contains_key(&workspace_a_id), "group must not be pruned");
}
#[test]
fn all_view_allows_ungrouped_into_group() {
    let mut ws = ws_with_two_workspaces_and_gap();
    let ungrouped = UNGROUPED_INDEX; // source_group == None
    ws.on_tab_drag(ungrouped, rect_over(A_BLOCK), &mut ctx);
    assert_eq!(ws.tabs[/*moved*/].group_id, Some(workspace_a_id), "ungrouped may join");
}
#[test]
fn all_view_allows_within_block_reorder() {
    let mut ws = ws_with_two_workspaces_and_gap();
    ws.on_tab_drag(A0, rect_over_member(A1), &mut ctx);
    assert_eq!(ws.tabs[/*moved*/].group_id, Some(workspace_a_id), "stays in A, just reordered");
}
```
> Build the `ws_with_two_workspaces_and_gap` helper using `new_workspace` + `assign_tab_to_group`. `rect_over(..)` returns a `RectF` positioned over the target block (mirror geometry helpers in existing drag tests; if none, position by reading `neighbor_drag_rect`-equivalent test rects).

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p app all_view_`
Expected: the `rejects_*` tests FAIL (today's code reassigns).

- [ ] **Step 3: Add the helper**

The guard must reject only when the *source* is a genuine workspace member — an **unpinned, non-collapsed** group. This is what keeps it from regressing existing grouped-tab drags (pinned groups, collapsed groups) which default `active_workspace_id == None` would otherwise trip:
```rust
/// In the ALL view, reject any drag that would change a *workspace member's*
/// group membership. Only applies when the source tab belongs to an unpinned,
/// non-collapsed group (i.e. a real workspace) — pinned/collapsed groups keep
/// their existing drag behavior. Ungrouped sources may still join a group;
/// within-group reorders are unaffected.
fn ws_drag_rejected(
    &self,
    source_group: Option<TabGroupId>,
    would_change_membership: bool,
) -> bool {
    if !FeatureFlag::GroupedTabs.is_enabled() || self.active_workspace_id.is_some() {
        return false;
    }
    let source_is_workspace = source_group
        .and_then(|gid| self.tab_groups.get(&gid))
        .is_some_and(|g| !g.pinned && !g.collapsed);
    source_is_workspace && would_change_membership
}
```
> Note: `active_workspace_id.is_some()` returning `false` here means "a pill is active, not ALL" — in that filtered view the drawer only shows one workspace's members, so cross-membership drags can't be expressed; the guard is only needed in ALL.

- [ ] **Step 4: Guard the membership branch**

In `on_tab_drag`, inside `if expanded_target != source_group && !pinned_into_unpinned_group {` (line 28142), at the very top of the block — before `leaving_pinned_group`/`assign_tab_to_group`:
```rust
// ALL-view prohibition: a workspace member may not change membership via drag.
// `expanded_target != source_group` here means the outcome WOULD change group_id
// (including expanded_target == None, i.e. dragged into the ungrouped gap).
if self.ws_drag_rejected(source_group, /* would_change_membership */ true) {
    return;
}
```

- [ ] **Step 5: Guard the swap fallthrough**

At the swap path, the guard must be the **last** check before `self.tabs.swap(new_index, current_index)` — specifically **after** both the existing pinned-mismatch early-return AND the `neighbor_collapsed_group` hop block (the block that calls `hop_tab_to_index` and `return`s). Placing it earlier would preempt the legitimate collapsed-group hop. Insert immediately before `self.tabs.swap(...)`:
```rust
// LAST check before the swap — after the pinned-mismatch return and the
// neighbor_collapsed_group hop block, so those legitimate paths still run.
let dragged_group = self.tabs[current_index].group_id;
let neighbor_group = self.tabs.get(new_index).and_then(|t| t.group_id);
let crosses_membership = dragged_group != neighbor_group;
if self.ws_drag_rejected(dragged_group, crosses_membership) {
    return;
}

self.tabs.swap(new_index, current_index);
```

- [ ] **Step 6: Run the matrix to verify pass**

Run: `cargo test -p app all_view_`
Expected: all PASS.

- [ ] **Step 7: Regression — grouped-tab drag tests still pass**

Run: `cargo test -p app on_tab_drag`
Expected: existing drag tests PASS. The guard is scoped (Step 3) to a source belonging to an **unpinned, non-collapsed** group, so existing tests exercising pinned/collapsed-group drags are unaffected. If a pre-existing test drags an *unpinned non-collapsed* grouped tab across a boundary and asserts the old reassign behavior, that test encodes pre-workspace semantics that the spec intentionally changes — update that single test's expectation to the new reject behavior (do not weaken the guard). Note any such test in the commit message.

- [ ] **Step 8: Commit**
```bash
git add app/src/workspace/view.rs
git commit -m "feat: ALL-view drag guard rejecting workspace membership changes"
```

---

## Task 5: Pill switcher strip UI

**Files:**
- Modify: `app/src/workspace/view/vertical_tabs.rs` — `render_vertical_tabs_panel` (~1657) to render the strip above the search input.
- Modify: `app/src/workspace/view.rs` — click/`+`/right-click action handlers.

**Interfaces:**
- Consumes: `active_workspace_id()`, `set_active_workspace_id()`, `new_workspace()` (T3); `workspace.tab_groups`.
- Produces: a `render_workspace_pills(workspace, app) -> Box<dyn Element>` helper and a `WorkspaceAction` variant set: `SelectWorkspace(Option<TabGroupId>)`, `CreateWorkspace`, `RenameWorkspace(TabGroupId)`, `SetWorkspaceColor(TabGroupId)`, `DeleteWorkspace(TabGroupId)`.

- [ ] **Step 1: Add the action variants**

Find the `WorkspaceAction` enum (used by `tab_right_click_menu: ViewHandle<Menu<WorkspaceAction>>`, view.rs ~1017) and add:
```rust
SelectWorkspace(Option<TabGroupId>),
CreateWorkspace,
RenameWorkspace(TabGroupId),
SetWorkspaceColor(TabGroupId),
DeleteWorkspace(TabGroupId),
```

- [ ] **Step 2: Render the strip (behind the flag)**

In `render_vertical_tabs_panel`, before the search input element, when `FeatureFlag::GroupedTabs.is_enabled()`, prepend `render_workspace_pills(workspace, app)`:
```rust
fn render_workspace_pills(workspace: &Workspace, app: &AppContext) -> Box<dyn Element> {
    // Horizontal flex: ALL pill, then one pill per tab_group (in a stable
    // order — iterate tab_groups sorted by first-member index in workspace.tabs
    // so pill order matches the visible block order), then a "+" pill.
    // Active pill tinted via SelectedTabColor + existing shared button themes.
    // ALL pill active when workspace.active_workspace_id().is_none().
    // Each pill dispatches WorkspaceAction::SelectWorkspace(Some(id)) / (None) on click,
    // and opens the pill context menu on right-click.
    // "+" dispatches WorkspaceAction::CreateWorkspace.
    // ... build with existing pill/button element helpers in this file ...
}
```
> Pill order: use `workspace.ordered_workspace_ids()` (T3 Step 6) — the single canonical ordering shared by snapshot save and block order. Do not re-derive a separate sort here.
> Color: use `group.color.resolve(None)` → tint via the existing button theme; do not author a new theme.

- [ ] **Step 3: Handle the actions**

In the `WorkspaceAction` dispatch match (where existing tab actions are handled in view.rs), add:
```rust
WorkspaceAction::SelectWorkspace(id) => self.set_active_workspace_id(id, ctx),
WorkspaceAction::CreateWorkspace => {
    let id = self.new_workspace(ctx);
    self.set_active_workspace_id(Some(id), ctx);
    // open the rename editor on the new pill (reuse tab_group_rename_editor flow)
}
WorkspaceAction::RenameWorkspace(id) => { /* reuse existing group-rename editor: tab_group_rename_editor */ }
WorkspaceAction::SetWorkspaceColor(id) => { /* reuse existing group color picker */ }
WorkspaceAction::DeleteWorkspace(id) => self.delete_workspace(id, ctx), // T7
```
> Rename/recolor reuse the **existing** tab-group rename editor (`tab_group_rename_editor`, view.rs:1008) and color flow — do not build new ones.

- [ ] **Step 4: Relabel the tab "move to group" action for workspaces**

The existing tab context-menu already has a "move to group" action (the grouped-tabs feature). Relabel its display string to "Move to workspace" and ensure its target-picker lists `self.tab_groups` as workspaces. When the active pill is a workspace, the action targets that workspace directly; when `ALL` is active there is no implicit target, so the action presents the workspace list as a submenu (reuse the existing group-target submenu — do not build a new menu). No membership semantics change; this is label + target wiring only.

- [ ] **Step 5: Build + manual smoke**

Run: `cargo build -p app`
Then `./script/run` — verify the strip renders with `ALL` + `+`, clicking `+` creates a pill, clicking a pill highlights it, and a tab's right-click shows "Move to workspace". (Filtering lands in T6; until then clicking a pill need not change the list.)

- [ ] **Step 6: Commit**
```bash
git add app/src/workspace/view.rs app/src/workspace/view/vertical_tabs.rs
git commit -m "feat: workspace pill switcher strip (ALL + pills + create)"
```

---

## Task 6: Filter the drawer by active workspace + filtered-drop remap

**Files:**
- Modify: `app/src/workspace/view/vertical_tabs.rs` — `visible_tabs` (~1776) to filter to the active workspace; `render_groups` (~1749) consumes it.
- Modify: `app/src/workspace/view.rs` — `calculate_updated_tab_index_vertical` (~28357) drop path so a filtered-drawer reorder resolves to the correct global index.
- Test: `app/src/workspace/view.rs`.

**Interfaces:**
- Consumes: `active_workspace_id()` (T3); existing `visible_tabs: Vec<(usize, Option<Vec<PaneId>>)>` (vertical_tabs.rs:1776).
- Produces: filtered `visible_tabs` (same type, fewer rows) and a global-index-correct drop on the filtered view.

- [ ] **Step 1: Filter `visible_tabs` by active workspace**

`visible_tabs` already pairs each row with its **global** `tab_index` (`Vec<(usize, …)>`). Extend the construction so that when `workspace.active_workspace_id()` is `Some(active)`, only tabs with `tab.group_id == Some(active)` are kept (applied in both the `query.is_empty()` and search branches):
```rust
let active_ws = workspace.active_workspace_id();
let keep = |tab: &TabData| active_ws.map_or(true, |id| tab.group_id == Some(id));
```
Apply `keep` inside the `.enumerate()...filter(_)` chains. Because the tuple already carries the global index, every downstream consumer keeps working — no index drift.

- [ ] **Step 2: Manual check — pill filters the list**

Run: `./script/run`. Create a workspace, assign a tab (use existing "move to group" menu), click the pill → only that tab shows; click `ALL` → all show.

- [ ] **Step 3: Write a failing filtered-drop test**

```rust
#[test]
fn filtered_reorder_resolves_global_index() {
    // Workspace A active (filtered drawer), A has members at global indices [2,5,6]
    // (non-contiguous gap deliberately, to prove remap). Drag A's first member
    // down past its next member; assert the resulting global order swaps the
    // right two global indices, not adjacent-by-rendered-row.
    let mut ws = ws_filtered_to_A_with_members(vec![2,5,6]);
    ws.on_tab_drag(2, rect_over_member(5), &mut ctx);
    // member originally at 2 should now sit after the member at 5
    assert_eq!(ws.tabs[/*expected*/].group_id, Some(a_id));
    // and the two A-members swapped order while the gap tabs (3,4) are untouched
}
```

- [ ] **Step 4: Run to verify it fails**

Run: `cargo test -p app filtered_reorder_resolves_global_index`
Expected: FAIL (drop computes against rendered geometry, lands wrong).

- [ ] **Step 5: Remap in the drop path**

In `calculate_updated_tab_index_vertical`, when a workspace pill is active, the rendered neighbors are only the active workspace's members. The function already returns a global index via `current_index ± 1`, but `± 1` assumes contiguity in the *rendered* list. Fix: when `self.active_workspace_id.is_some()`, compute the previous/next **rendered** member's global index instead of `current_index ± 1`:
```rust
let members: Vec<usize> = self
    .tabs
    .iter()
    .enumerate()
    .filter(|(_, t)| t.group_id == self.active_workspace_id)
    .map(|(i, _)| i)
    .collect();
// find current_index's position among members, then the above/below neighbor's
// GLOBAL index; compare midpoints against those neighbors and return the
// neighbor's global index (not current_index ± 1).
```
Keep the existing unfiltered behavior (ALL view / `active_workspace_id.is_none()`) unchanged.

- [ ] **Step 6: Run to verify it passes**

Run: `cargo test -p app filtered_reorder_resolves_global_index`
Expected: PASS. Then `cargo test -p app calculate_updated_tab_index` → existing tests still PASS.

- [ ] **Step 7: Commit**
```bash
git add app/src/workspace/view.rs app/src/workspace/view/vertical_tabs.rs
git commit -m "feat: filter drawer by active workspace + filtered-drop global-index remap"
```

---

## Task 7: Delete workspace — unassign tabs, prune row, reset active

**Files:**
- Modify: `app/src/workspace/view.rs` — `delete_workspace` method (called from T5's `DeleteWorkspace` action).
- Test: `app/src/workspace/view.rs`.

**Interfaces:**
- Consumes: `assign_tab_to_group` (view.rs:7463), `prune_empty_tab_group` (7498), `active_workspace_id` (T3).
- Produces: `fn delete_workspace(&mut self, id: TabGroupId, ctx: &mut ViewContext<Self>)`.

- [ ] **Step 1: Write failing tests**

```rust
#[test]
fn delete_workspace_unassigns_members_and_resets_active() {
    let mut ws = test_workspace();
    let id = ws.new_workspace(&mut ctx);
    // assign two tabs to it
    ws.assign_tab_to_group(0, Some(id), &mut ctx);
    ws.assign_tab_to_group(1, Some(id), &mut ctx);
    ws.set_active_workspace_id(Some(id), &mut ctx);

    ws.delete_workspace(id, &mut ctx);

    assert!(ws.tabs.iter().all(|t| t.group_id != Some(id)), "members unassigned");
    assert!(!ws.tab_groups.contains_key(&id), "group row removed");
    assert_eq!(ws.active_workspace_id(), None, "active reset to ALL");
}
#[test]
fn delete_inactive_workspace_keeps_active() {
    let mut ws = test_workspace();
    let a = ws.new_workspace(&mut ctx);
    let b = ws.new_workspace(&mut ctx);
    ws.set_active_workspace_id(Some(a), &mut ctx);
    ws.delete_workspace(b, &mut ctx);
    assert_eq!(ws.active_workspace_id(), Some(a), "unrelated active unchanged");
}
```

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p app delete_workspace delete_inactive_workspace`
Expected: FAIL (`delete_workspace` undefined).

- [ ] **Step 3: Implement**
```rust
fn delete_workspace(&mut self, id: TabGroupId, ctx: &mut ViewContext<Self>) {
    // 1. Unassign all members (group_id = None). Iterate indices to satisfy the
    //    borrow checker; assign_tab_to_group takes &mut self.
    let member_indices: Vec<usize> = self
        .tabs
        .iter()
        .enumerate()
        .filter(|(_, t)| t.group_id == Some(id))
        .map(|(i, _)| i)
        .collect();
    for idx in member_indices {
        self.assign_tab_to_group(idx, None, ctx);
    }
    // 2. Remove the group row (now empty).
    self.tab_groups.remove(&id);
    // 3. If it was the active pill, reset to ALL.
    if self.active_workspace_id == Some(id) {
        self.active_workspace_id = None;
    }
    ctx.notify();
}
```
> If `assign_tab_to_group(.., None, ..)` itself triggers `prune_empty_tab_group`, step 2's `remove` is a harmless no-op — keep it for clarity and to cover the no-members case.

- [ ] **Step 4: Run to verify pass**

Run: `cargo test -p app delete_workspace delete_inactive_workspace`
Expected: PASS.

- [ ] **Step 5: Manual end-to-end**

Run: `./script/run`. Create two workspaces, assign tabs, select one, right-click → Delete → its tabs return to ALL, pill disappears, drawer falls back to ALL. Restart → drawer reopens to last-selected workspace (verifies T2+T3 persistence).

- [ ] **Step 6: Commit**
```bash
git add app/src/workspace/view.rs
git commit -m "feat: delete workspace — unassign tabs, prune, reset active to ALL"
```

---

## Final verification (after all tasks)

- [ ] `cargo build -p app -p persistence` — clean.
- [ ] `cargo test -p app -p persistence` — all green (per `fix-errors`/`rust-unit-tests` skills; run presubmit if preparing a PR).
- [ ] `./script/run` full manual pass against the spec's Testing → "Manual verification" list: create/rename/recolor/delete workspaces, assign tabs, switch pills, reorder inside a pill and in ALL (cross-block drag rejected), restart and confirm the drawer reopens to the last-selected workspace.
- [ ] Confirm everything new is behind `FeatureFlag::GroupedTabs` — with the flag off, the drawer is byte-for-byte today's behavior (no pill strip).
