# Tab Workspaces v2 — Two-Level Nesting Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn the shipped flat tab-workspaces feature into a 2-level Workspace → Group → Tab hierarchy, where a Workspace contains its own groups and tabs, `ALL` is a flat aggregate, and a grouped child tab inherits its group color but can override it.

**Architecture:** A `TabGroup` gains `is_workspace: bool` (pill vs accordion group) and `workspace_id: Option<TabGroupId>` (which workspace a group belongs to). `TabData` gains `workspace_id`. The flat `Vec<TabData>` is kept; `group_id` retains its v1 contiguity, `workspace_id` is a pure label (loose). The hard part is migrating every v1 site that read `group_id` AS workspace membership over to `workspace_id`.

**Tech Stack:** Rust, diesel + SQLite (`crates/persistence`), Warp GPUI view layer (`app/src/workspace`).

## Global Constraints

- Feature gate: **`FeatureFlag::GroupedTabs`** — no new flag. Flag off ⇒ stock drawer.
- Crate name is **`warp`**: `cargo build -p warp` / `cargo test -p warp`. Build needs `protoc` + Metal (installed).
- Run locally: `./script/run --features vertical_tabs --features grouped_tabs`.
- **Cross-membership invariant:** a tab's `group_id`, when set, must point to a group whose `workspace_id == tab.workspace_id`.
- New workspaces/groups normalize `pinned=false`, `collapsed=false`.
- Unit harness has **no rendered frame** (`on_tab_drag`/`element_position_by_id`/`neighbor_drag_rect` → `None`). Test logic via helpers, not drag end-to-end.
- Spec: `docs/superpowers/specs/2026-06-30-tab-workspaces-v2-nesting-design.md`.

---

## File Structure

| File | Responsibility | Tasks |
|------|----------------|-------|
| `app/src/workspace/tab_group.rs` | `TabGroup` += `is_workspace`, `workspace_id` | T1 |
| `app/src/tab.rs` | `TabData` += `workspace_id` | T1 |
| `app/src/workspace/view.rs` | discriminator, creation inheritance, the 8 migration sites, moves, drag guard, delete, invariant, color resolver | T2–T7 |
| `app/src/workspace/view/vertical_tabs.rs` | keep predicate, pill filter, kebab menu item | T3, T6 |
| `app/src/app_state.rs` | snapshot fields | T8 |
| `crates/persistence/{migrations,schema.rs,model.rs}` + `app/src/persistence/sqlite.rs` | 3 columns + two-pass load | T8 |

Dependency order: T1 (model) → T2 (discriminator + invariant in assign) → T3 (the group_id→workspace_id migration) → then T4 (creation), T5 (moves), T6 (drag guard), T7 (color), T8 (persistence) — T4–T8 depend on T1-T3 but are independent of each other.

---

## Task 1: Data model — add the new fields

**Files:**
- Modify: `app/src/workspace/tab_group.rs` (`TabGroup` struct + `new()`)
- Modify: `app/src/tab.rs` (`TabData` struct + constructor)
- Test: inline `#[cfg(test)]` in `tab_group.rs`

**Interfaces:**
- Produces: `TabGroup.is_workspace: bool`, `TabGroup.workspace_id: Option<TabGroupId>`; `TabData.workspace_id: Option<TabGroupId>`. `TabGroup::new()` defaults both group fields to `false`/`None`.

- [ ] **Step 1: Add fields to `TabGroup`**

In `app/src/workspace/tab_group.rs`, add to the struct (after `pinned`):
```rust
    /// True when this TabGroup is a Workspace (renders as a pill), false when it
    /// is an accordion tab-group. Discriminates the two concepts that share this type.
    pub is_workspace: bool,
    /// For a group (is_workspace == false): which workspace it belongs to.
    /// `None` = an ALL-level group. Ignored when is_workspace == true.
    pub workspace_id: Option<TabGroupId>,
```
In `TabGroup::new()`, add `is_workspace: false,` and `workspace_id: None,`.

- [ ] **Step 2: Add field to `TabData`**

In `app/src/tab.rs`, after `group_id`:
```rust
    /// Workspace this tab belongs to, if any. Distinct from `group_id`: a tab can
    /// be in a workspace AND a group (the group must belong to the same workspace).
    pub workspace_id: Option<TabGroupId>,
```
In `TabData::new`, initialize `workspace_id: None,`.

- [ ] **Step 3: Build to find all construction sites**

Run: `cargo build -p warp 2>&1 | grep -A2 "missing field"`
Expected: compile errors at every `TabGroup { .. }` and `TabData { .. }` literal lacking the new fields. Add `is_workspace: false, workspace_id: None` / `workspace_id: None` at each (snapshot-restore sites get real values in T8 — for now `None`/`false`).

- [ ] **Step 4: Add a defaults test**
```rust
#[test]
fn new_tab_group_defaults_is_workspace_false() {
    let g = TabGroup::new();
    assert!(!g.is_workspace);
    assert_eq!(g.workspace_id, None);
}
```
Run: `cargo test -p warp new_tab_group_defaults_is_workspace_false` → PASS.

- [ ] **Step 5: Commit**
```bash
git add app/src/workspace/tab_group.rs app/src/tab.rs
git commit -m "feat(workspaces-v2): add is_workspace/workspace_id to TabGroup and workspace_id to TabData"
```

---

## Task 2: Discriminator + invariant at `assign_tab_to_group`

**Files:**
- Modify: `app/src/workspace/view.rs` — `new_workspace` (`~7080`), `create_new_tab_group` (`~6987`), `assign_tab_to_group` (`~7561`)
- Test: `app/src/workspace/view_tests.rs`

**Interfaces:**
- Consumes: T1 fields.
- Produces: `new_workspace` creates `is_workspace=true` groups; `assign_tab_to_group` maintains the invariant (sets `tab.workspace_id` from the target group's `workspace_id`).

- [ ] **Step 1: Failing tests**
```rust
#[test]
fn new_workspace_sets_is_workspace_true() {
    let _g = FeatureFlag::GroupedTabs.override_enabled(true);
    let mut ws = test_workspace();
    let id = ws.new_workspace(&mut ctx);
    assert!(ws.tab_groups[&id].is_workspace);
}
#[test]
fn create_group_sets_is_workspace_false() {
    let _g = FeatureFlag::GroupedTabs.override_enabled(true);
    let mut ws = test_workspace();
    ws.create_new_tab_group(&mut ctx);
    let gid = ws.tabs.iter().find_map(|t| t.group_id).unwrap();
    assert!(!ws.tab_groups[&gid].is_workspace);
}
#[test]
fn assign_to_group_adopts_group_workspace() {
    let _g = FeatureFlag::GroupedTabs.override_enabled(true);
    let mut ws = test_workspace();
    // group belongs to workspace W
    let w = ws.new_workspace(&mut ctx);
    let gid = { let mut g = TabGroup::new(); g.workspace_id = Some(w); let id = g.id; ws.tab_groups.insert(id, g); id };
    ws.assign_tab_to_group(0, Some(gid), &mut ctx);
    assert_eq!(ws.tabs[0].group_id, Some(gid));
    assert_eq!(ws.tabs[0].workspace_id, Some(w), "tab adopts the group's workspace");
}
```
> Use the real `test_workspace()`/ctx harness from the existing view_tests (mirror the v1 tests).

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p warp new_workspace_sets_is_workspace create_group_sets_is_workspace assign_to_group_adopts_group_workspace`
Expected: FAIL.

- [ ] **Step 3: Set `is_workspace` in `new_workspace`**

In `new_workspace` (`~7080`), after `let mut group = TabGroup::new();`... actually `new_workspace` currently binds `let group = TabGroup::new();` immutably. Change to:
```rust
let mut group = TabGroup::new();
group.is_workspace = true;
let id = group.id;
self.tab_groups.insert(id, group);
```
Leave `create_new_tab_group` (`~6987`) as-is (its `TabGroup::new()` already yields `is_workspace=false`); if it's active inside a workspace, set its `workspace_id` (handled in T4 creation-inheritance — for now leave `None`).

- [ ] **Step 4: Maintain the invariant in `assign_tab_to_group`**

In `assign_tab_to_group` (`~7561`), after the existing bounds check and where it sets the tab's `group_id`, also set `workspace_id`:
```rust
// Maintain the cross-membership invariant: a tab joining a group adopts that
// group's workspace. Assigning group_id = None leaves workspace_id unchanged.
if let Some(gid) = group_id {
    if let Some(group) = self.tab_groups.get(&gid) {
        let group_ws = group.workspace_id;
        self.tabs[tab_index].workspace_id = group_ws;
    }
}
self.tabs[tab_index].group_id = group_id;
```
> Place the `workspace_id` write before the existing `group_id` assignment line; keep whatever else the function already does (pruning, notify).

- [ ] **Step 5: Run to verify pass**

Run: `cargo test -p warp new_workspace_sets_is_workspace create_group_sets_is_workspace assign_to_group_adopts_group_workspace` → PASS.

- [ ] **Step 6: Commit**
```bash
git add app/src/workspace/view.rs app/src/workspace/view_tests.rs
git commit -m "feat(workspaces-v2): is_workspace discriminator + invariant in assign_tab_to_group"
```

---

## Task 3: Migrate the 8 `group_id`-as-workspace sites to `workspace_id`

This is the core correctness task. Each site currently reads `group_id` as workspace membership; migrate to `workspace_id`.

**Files:**
- Modify: `app/src/workspace/view/vertical_tabs.rs` — keep predicate (`~1911`)
- Modify: `app/src/workspace/view.rs` — members builder (`~28589`), `ordered_workspace_ids` (`~7116`), `delete_workspace` (`~7091`)
- Test: `app/src/workspace/view_tests.rs`

> Sites 3 (new_tab), 7 (snapshot), 8 (ordinal) are handled in T4/T8 respectively — this task does the four pure read/filter sites.

**Interfaces:**
- Consumes: T1/T2.
- Produces: pill filter by `is_workspace`; workspace filter by `workspace_id`; `delete_workspace` clears `workspace_id`.

- [ ] **Step 1: Failing tests**
```rust
#[test]
fn keep_predicate_filters_by_workspace_id() {
    let _g = FeatureFlag::GroupedTabs.override_enabled(true);
    let mut ws = test_workspace();
    let w = ws.new_workspace(&mut ctx);
    ws.tabs[0].workspace_id = Some(w);
    // tab 1 stays ALL-level (None)
    ws.set_active_workspace_id(Some(w), &mut ctx);
    let visible: Vec<usize> = ws.workspace_visible_tab_indices(); // helper added below
    assert_eq!(visible, vec![0], "only the workspace-w tab is visible");
}
#[test]
fn delete_workspace_clears_workspace_id_not_group_id() {
    let _g = FeatureFlag::GroupedTabs.override_enabled(true);
    let mut ws = test_workspace();
    let w = ws.new_workspace(&mut ctx);
    ws.tabs[0].workspace_id = Some(w);
    let gid = { let mut g = TabGroup::new(); g.workspace_id = Some(w); let id=g.id; ws.tab_groups.insert(id,g); id };
    ws.tabs[0].group_id = Some(gid);
    ws.delete_workspace(w, &mut ctx);
    assert_eq!(ws.tabs[0].workspace_id, None, "tab falls to ALL");
    assert_eq!(ws.tabs[0].group_id, Some(gid), "tab keeps its group");
    assert_eq!(ws.tab_groups[&gid].workspace_id, None, "group falls to ALL-level");
    assert!(!ws.tab_groups.contains_key(&w), "workspace row removed");
}
#[test]
fn ordered_workspace_ids_only_workspaces() {
    let _g = FeatureFlag::GroupedTabs.override_enabled(true);
    let mut ws = test_workspace();
    let w = ws.new_workspace(&mut ctx);
    ws.create_new_tab_group(&mut ctx); // a non-workspace group
    let ids = ws.ordered_workspace_ids();
    assert!(ids.contains(&w));
    assert_eq!(ids.len(), 1, "only the workspace, not the group");
}
```
> Add a tiny test helper `workspace_visible_tab_indices(&self) -> Vec<usize>` that applies the keep predicate over `self.tabs` (the same predicate the renderer uses), so the filter is testable without a rendered frame. Put it next to the keep predicate logic.

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p warp keep_predicate_filters_by_workspace_id delete_workspace_clears_workspace_id ordered_workspace_ids_only_workspaces`
Expected: FAIL.

- [ ] **Step 3: Migrate the keep predicate (site 1)**

In `vertical_tabs.rs:~1911`, change:
```rust
let keep = |tab: &TabData| active_ws.map_or(true, |id| tab.group_id == Some(id));
```
to:
```rust
let keep = |tab: &TabData| active_ws.map_or(true, |id| tab.workspace_id == Some(id));
```
Add the testable helper on `Workspace`:
```rust
#[cfg(test)]
pub(crate) fn workspace_visible_tab_indices(&self) -> Vec<usize> {
    let active = self.active_workspace_id;
    self.tabs.iter().enumerate()
        .filter(|(_, t)| active.map_or(true, |id| t.workspace_id == Some(id)))
        .map(|(i, _)| i).collect()
}
```

- [ ] **Step 4: Migrate the members builder (site 2)**

In `view.rs:~28589` (the filtered-drop members list feeding `neighbor_global_index`), change the filter from `t.group_id == Some(active_workspace_id)` to `t.workspace_id == Some(active_workspace_id)`.

- [ ] **Step 5: Migrate `ordered_workspace_ids` (site 4)**

In `view.rs:~7116`, filter to workspaces and order stably:
```rust
fn ordered_workspace_ids(&self) -> Vec<TabGroupId> {
    let mut ids: Vec<TabGroupId> = self
        .tab_groups
        .iter()
        .filter(|(_, g)| g.is_workspace)
        .map(|(id, _)| *id)
        .collect();
    // Stable order by first member tab's position (workspace axis), empty last.
    ids.sort_by_key(|wid| {
        self.tabs.iter().position(|t| t.workspace_id == Some(*wid)).unwrap_or(usize::MAX)
    });
    ids
}
```

- [ ] **Step 6: Migrate `delete_workspace` (site 5)**

Rewrite `delete_workspace` (`~7091`) to clear `workspace_id` (not `group_id`):
```rust
fn delete_workspace(&mut self, id: TabGroupId, ctx: &mut ViewContext<Self>) {
    // Tabs in this workspace fall to ALL (keep their group_id).
    for tab in self.tabs.iter_mut().filter(|t| t.workspace_id == Some(id)) {
        tab.workspace_id = None;
    }
    // Groups belonging to this workspace become ALL-level (keep group_id grouping).
    for group in self.tab_groups.values_mut().filter(|g| g.workspace_id == Some(id)) {
        group.workspace_id = None;
    }
    self.tab_groups.remove(&id);
    if self.active_workspace_id == Some(id) {
        self.active_workspace_id = None;
    }
    ctx.notify();
}
```

- [ ] **Step 7: Run to verify pass**

Run: `cargo test -p warp keep_predicate_filters_by_workspace_id delete_workspace_clears_workspace_id ordered_workspace_ids_only_workspaces` → PASS.
Then `cargo test -p warp on_tab_drag` → existing drag tests still PASS.

- [ ] **Step 8: Commit**
```bash
git add app/src/workspace/view.rs app/src/workspace/view/vertical_tabs.rs app/src/workspace/view_tests.rs
git commit -m "feat(workspaces-v2): migrate group_id-as-workspace sites (keep predicate, members builder, ordered_workspace_ids, delete_workspace) to workspace_id"
```

---

## Task 4: Creation inheritance — `new_tab_index_and_group` returns a triple

**Files:**
- Modify: `app/src/workspace/view.rs` — `new_tab_index_and_group` (`~12596`) + its 7 consumers; `create_new_tab_group` (`~6987`)
- Test: `app/src/workspace/view_tests.rs`

**Interfaces:**
- Produces: `new_tab_index_and_group(&self, ctx) -> (usize, Option<TabGroupId>, Option<TabGroupId>)` = `(insert_idx, workspace_id, group_id)`.

- [ ] **Step 1: Failing tests**
```rust
#[test]
fn new_tab_in_workspace_inherits_workspace_not_group() {
    let _g = FeatureFlag::GroupedTabs.override_enabled(true);
    let mut ws = test_workspace();
    let w = ws.new_workspace(&mut ctx);
    ws.set_active_workspace_id(Some(w), &mut ctx);
    ws.add_terminal_tab(false, &mut ctx);
    let i = ws.active_tab_index();
    assert_eq!(ws.tabs[i].workspace_id, Some(w));
    assert_eq!(ws.tabs[i].group_id, None);
}
#[test]
fn new_group_in_workspace_belongs_to_it() {
    let _g = FeatureFlag::GroupedTabs.override_enabled(true);
    let mut ws = test_workspace();
    let w = ws.new_workspace(&mut ctx);
    ws.set_active_workspace_id(Some(w), &mut ctx);
    ws.create_new_tab_group(&mut ctx);
    let gid = ws.tabs.iter().find_map(|t| t.group_id).unwrap();
    assert_eq!(ws.tab_groups[&gid].workspace_id, Some(w));
}
```

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p warp new_tab_in_workspace_inherits_workspace new_group_in_workspace_belongs_to_it`
Expected: FAIL (today the tab gets `group_id = w`, no `workspace_id`).

- [ ] **Step 3: Re-sign `new_tab_index_and_group`**
```rust
fn new_tab_index_and_group(&self, ctx: &AppContext) -> (usize, Option<TabGroupId>, Option<TabGroupId>) {
    let (workspace_id, group_id) = if FeatureFlag::GroupedTabs.is_enabled() {
        match self.active_workspace_id {
            // Pill active: new tab joins the workspace, ungrouped.
            Some(w) => (Some(w), None),
            // ALL view: inherit the focused tab's group for accordion grouping.
            None => (None, self.tabs.get(self.active_tab_index).and_then(|t| t.group_id)),
        }
    } else {
        (None, None)
    };

    let insert_idx = match TabSettings::as_ref(ctx).new_tab_placement {
        NewTabPlacement::AfterAllTabs => {
            if let Some(w) = workspace_id {
                // End of the workspace's filtered run (workspace axis is loose).
                self.tabs.iter().rposition(|t| t.workspace_id == Some(w))
                    .map(|p| p + 1).unwrap_or_else(|| self.tab_count())
            } else {
                group_id.and_then(|gid| self.index_after_group(gid))
                    .unwrap_or_else(|| self.tab_count())
            }
        }
        NewTabPlacement::AfterCurrentTab => self.active_tab_index + 1,
    };
    let insert_idx = if group_id.is_none() && workspace_id.is_none() {
        self.clamp_to_unpinned_region(&self.tabs, insert_idx)
    } else {
        insert_idx
    };
    (insert_idx, workspace_id, group_id)
}
```

- [ ] **Step 4: Update all 7 consumers**

At each call site — `8551`, `8742`, `8808`, `12681`, `12888`, `12940`, `16515` — change the destructure from `let (new_idx, group_id) = self.new_tab_index_and_group(ctx);` to:
```rust
let (new_idx, workspace_id, group_id) = self.new_tab_index_and_group(ctx);
```
and set both on the created `TabData` (the code already assigns `group_id` after insert; add the matching `self.tabs[new_idx].workspace_id = workspace_id;` alongside, or set both fields where the `TabData` is built). Run `cargo build -p warp` and fix each site the compiler flags.

- [ ] **Step 5: Set group's `workspace_id` in `create_new_tab_group`**

In `create_new_tab_group` (`~6987`), after `let group = TabGroup::new();`, before insert, set the group's workspace to the active one:
```rust
let mut group = TabGroup::new();
group.workspace_id = self.active_workspace_id; // group belongs to the active workspace (None in ALL)
let group_id = group.id;
self.tab_groups.insert(group_id, group);
```
(The new tab created by this fn then routes through `assign_tab_to_group`, which T2 made adopt the group's `workspace_id` — so the member tab gets the workspace too.)

- [ ] **Step 6: Run to verify pass**

Run: `cargo test -p warp new_tab_in_workspace_inherits_workspace new_group_in_workspace_belongs_to_it` → PASS. Then `cargo test -p warp` (full) — no regressions in tab-creation tests.

- [ ] **Step 7: Commit**
```bash
git add app/src/workspace/view.rs app/src/workspace/view_tests.rs
git commit -m "feat(workspaces-v2): new tabs/groups inherit the active workspace (new_tab_index_and_group triple)"
```

---

## Task 5: Menu moves — move tab → workspace, move group → workspace

**Files:**
- Modify: `app/src/workspace/view.rs` — new methods + action handlers
- Modify: `app/src/workspace/view/vertical_tabs.rs` — group kebab menu item
- Test: `app/src/workspace/view_tests.rs`

**Interfaces:**
- Produces: `fn move_tab_to_workspace(&mut self, tab_index: usize, ws: Option<TabGroupId>, ctx)`; `fn move_group_to_workspace(&mut self, group_id: TabGroupId, ws: Option<TabGroupId>, ctx)`.

- [ ] **Step 1: Failing tests**
```rust
#[test]
fn move_tab_to_workspace_degroups() {
    let _g = FeatureFlag::GroupedTabs.override_enabled(true);
    let mut ws = test_workspace();
    let a = ws.new_workspace(&mut ctx);
    let b = ws.new_workspace(&mut ctx);
    let gid = { let mut g=TabGroup::new(); g.workspace_id=Some(a); let id=g.id; ws.tab_groups.insert(id,g); id };
    ws.tabs[0].workspace_id = Some(a); ws.tabs[0].group_id = Some(gid);
    ws.move_tab_to_workspace(0, Some(b), &mut ctx);
    assert_eq!(ws.tabs[0].workspace_id, Some(b));
    assert_eq!(ws.tabs[0].group_id, None, "moving a tab degroups it");
}
#[test]
fn move_group_to_workspace_relocates_members() {
    let _g = FeatureFlag::GroupedTabs.override_enabled(true);
    let mut ws = test_workspace();
    let a = ws.new_workspace(&mut ctx);
    let b = ws.new_workspace(&mut ctx);
    let gid = { let mut g=TabGroup::new(); g.workspace_id=Some(a); let id=g.id; ws.tab_groups.insert(id,g); id };
    ws.tabs[0].workspace_id=Some(a); ws.tabs[0].group_id=Some(gid);
    ws.tabs[1].workspace_id=Some(a); ws.tabs[1].group_id=Some(gid);
    ws.move_group_to_workspace(gid, Some(b), &mut ctx);
    assert_eq!(ws.tab_groups[&gid].workspace_id, Some(b));
    assert_eq!(ws.tabs[0].workspace_id, Some(b));
    assert_eq!(ws.tabs[1].workspace_id, Some(b));
    assert_eq!(ws.tabs[0].group_id, Some(gid), "members keep their group");
}
```

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p warp move_tab_to_workspace_degroups move_group_to_workspace_relocates_members`
Expected: FAIL (methods undefined).

- [ ] **Step 3: Implement the two methods**
```rust
fn move_tab_to_workspace(&mut self, tab_index: usize, ws: Option<TabGroupId>, ctx: &mut ViewContext<Self>) {
    if let Some(tab) = self.tabs.get_mut(tab_index) {
        tab.workspace_id = ws;
        tab.group_id = None; // degroup: its old group belonged to the old workspace
    }
    ctx.notify();
}

fn move_group_to_workspace(&mut self, group_id: TabGroupId, ws: Option<TabGroupId>, ctx: &mut ViewContext<Self>) {
    if let Some(group) = self.tab_groups.get_mut(&group_id) {
        group.workspace_id = ws;
    }
    for tab in self.tabs.iter_mut().filter(|t| t.group_id == Some(group_id)) {
        tab.workspace_id = ws; // members ride along, keep group_id
    }
    ctx.notify();
}
```

- [ ] **Step 4: Wire the actions**

Add `WorkspaceAction::MoveTabToWorkspace(usize, Option<TabGroupId>)` and `MoveGroupToWorkspace(TabGroupId, Option<TabGroupId>)` to the enum; dispatch them to the two methods in the action match (mirror the v1 action handlers). Relabel/extend the existing tab "Move to workspace" submenu to call `MoveTabToWorkspace`, and add a "Move group to workspace" item to the group kebab menu (`vertical_tabs.rs`, the group header's existing kebab) that opens a workspace-list submenu dispatching `MoveGroupToWorkspace`. Reuse the existing submenu builder used for "Move to workspace" — no new menu system.

- [ ] **Step 5: Run to verify pass**

Run: `cargo test -p warp move_tab_to_workspace_degroups move_group_to_workspace_relocates_members` → PASS.

- [ ] **Step 6: Commit**
```bash
git add app/src/workspace/view.rs app/src/workspace/view/vertical_tabs.rs app/src/workspace/view_tests.rs
git commit -m "feat(workspaces-v2): move-tab-to-workspace (degroups) and move-group-to-workspace (relocates members)"
```

---

## Task 5b: Wire the move-to-workspace menus (deferred from T5)

T5 landed the move *logic* (`move_tab_to_workspace`, `move_group_to_workspace`) + the `WorkspaceAction` variants + dispatch. This task wires the UI triggers. **Discovery from T5:** v1's "Move to workspace" label is actually the old move-to-**group** sidecar relabeled (`tab.rs:64` `MOVE_TO_GROUP_LABEL = "Move to workspace"`), backed by single-purpose sidecar infra (`MOVE_TO_GROUP_SIDECAR_*`, label-keyed hover at `view.rs:~10126`). It moves tabs into `tab_groups` via the old assign path — the v1 conflation. This task untangles it.

**Files:**
- Modify: `app/src/workspace/view.rs` — generalize the move-destination sidecar to be label-driven (serve a workspace list and a group list)
- Modify: `app/src/workspace/view/vertical_tabs.rs` — group kebab "Move group to workspace" item
- Modify: `app/src/tab.rs` — the tab "Move to workspace" submenu now lists WORKSPACES and dispatches `MoveTabToWorkspace` (degroups), separate from any "Move to group" submenu

**Interfaces:**
- Consumes (from T5): `WorkspaceAction::MoveTabToWorkspace(usize, Option<TabGroupId>)`, `MoveGroupToWorkspace(TabGroupId, Option<TabGroupId>)`; the two `move_*` methods.

- [ ] **Step 1: Generalize the sidecar to be label-driven**

Read `view.rs:~10095-10210` (the `MOVE_TO_GROUP_LABEL`-keyed sidecar hover/render). Generalize so the sidecar can be opened for more than one parent label, each populating a different item list. Keep the existing "move to group" behavior intact; add a "move to workspace" parent that lists `ordered_workspace_ids()` (the workspaces) plus an `ALL` entry, each dispatching `MoveTabToWorkspace(tab_index, Some(ws)|None)`.

- [ ] **Step 2: Tab menu — "Move to workspace" lists workspaces, degroups**

In `tab.rs` (the tab right-click menu builder, ~596), ensure the "Move to workspace" submenu parent lists workspaces (`is_workspace` groups), dispatching `MoveTabToWorkspace`. If a separate "Move to group" submenu is also wanted, it lists non-workspace groups dispatching the group-assign path — but the workspace move must call `MoveTabToWorkspace` (which degroups), NOT `assign_tab_to_group`.

- [ ] **Step 3: Group kebab — "Move group to workspace"**

In `vertical_tabs.rs`, the accordion group header kebab menu: add a "Move group to workspace" item opening the (now label-driven) sidecar with the workspace list, dispatching `MoveGroupToWorkspace(group_id, Some(ws)|None)`.

- [ ] **Step 4: Build + manual smoke**

`cargo build -p warp`, then `./script/run --features vertical_tabs --features grouped_tabs`: right-click a tab → Move to workspace → pick one → tab degroups and appears in that workspace. Right-click a group header → Move group to workspace → whole group relocates.

- [ ] **Step 5: Commit**
```bash
git add app/src/workspace/view.rs app/src/workspace/view/vertical_tabs.rs app/src/tab.rs
git commit -m "feat(workspaces-v2): wire move-to-workspace menus (tab degroups, group relocates) via label-driven sidecar"
```

> Reuse the generalized sidecar — do NOT build a parallel menu system (warp-ui-guidelines). If the sidecar can't be cleanly generalized, escalate before building a second one.

---

## Task 6: Re-sign the drag guard for cross-workspace `group_id` changes

**Files:**
- Modify: `app/src/workspace/view.rs` — `ws_drag_rejected` (`~7066`) + 2 call sites (`~28350`, `~28447`)
- Test: `app/src/workspace/view_tests.rs`

**Interfaces:**
- Produces: `fn ws_drag_rejected(&self, tab_workspace_id: Option<TabGroupId>, target_group_id: Option<TabGroupId>) -> bool`.

- [ ] **Step 1: Failing tests**
```rust
#[test]
fn drag_guard_rejects_cross_workspace_group() {
    let _g = FeatureFlag::GroupedTabs.override_enabled(true);
    let mut ws = test_workspace();
    let a = ws.new_workspace(&mut ctx);
    // group belongs to ALL-level (None)
    let all_group = { let mut g=TabGroup::new(); let id=g.id; ws.tab_groups.insert(id,g); id };
    // tab in workspace A dropping onto an ALL-level group -> reject
    assert!(ws.ws_drag_rejected(Some(a), Some(all_group)));
    // same-workspace target -> allow
    let a_group = { let mut g=TabGroup::new(); g.workspace_id=Some(a); let id=g.id; ws.tab_groups.insert(id,g); id };
    assert!(!ws.ws_drag_rejected(Some(a), Some(a_group)));
    // None target (ungroup / loose) -> allow
    assert!(!ws.ws_drag_rejected(Some(a), None));
}
```

- [ ] **Step 2: Run to verify it fails**

Run: `cargo test -p warp drag_guard_rejects_cross_workspace_group`
Expected: FAIL (signature mismatch / old guard).

- [ ] **Step 3: Re-sign the guard**
```rust
/// Reject a drag whose drop would set the tab's group_id to a group in a
/// DIFFERENT workspace than the tab. None target (ungroup) is always allowed.
fn ws_drag_rejected(
    &self,
    tab_workspace_id: Option<TabGroupId>,
    target_group_id: Option<TabGroupId>,
) -> bool {
    if !FeatureFlag::GroupedTabs.is_enabled() {
        return false;
    }
    match target_group_id.and_then(|gid| self.tab_groups.get(&gid)) {
        Some(group) => group.workspace_id != tab_workspace_id,
        None => false,
    }
}
```
Remove the old `active_workspace_id.is_some()` short-circuit and the pinned/collapsed heuristic.

- [ ] **Step 4: Update the two call sites**

- Grouping path (`~28350`): replace the old call with
  `if self.ws_drag_rejected(self.tabs[current_index].workspace_id, expanded_target) { return; }`
  (where `expanded_target: Option<TabGroupId>` is the resolved target group already in scope).
- Swap/reorder path (`~28447`): compute the neighbor's group and call
  `if self.ws_drag_rejected(self.tabs[current_index].workspace_id, self.tabs[new_index].group_id) { return; }`
  immediately before `self.tabs.swap(...)` (after the existing pinned-mismatch and collapsed-hop blocks).

Run `cargo build -p warp`; fix any arg-count errors at the two sites.

- [ ] **Step 5: Run to verify pass**

Run: `cargo test -p warp drag_guard_rejects_cross_workspace_group` → PASS. Then `cargo test -p warp on_tab_drag` → existing drag tests PASS.

- [ ] **Step 6: Commit**
```bash
git add app/src/workspace/view.rs app/src/workspace/view_tests.rs
git commit -m "feat(workspaces-v2): re-sign drag guard to reject cross-workspace group_id changes (both call sites)"
```

---

## Task 7: Child-tab color inheritance with override

**Files:**
- Modify: `app/src/workspace/view.rs` — `effective_tab_color` (`~5174`)
- Test: `app/src/workspace/view_tests.rs`

**Interfaces:**
- Produces: `effective_tab_color` inverts precedence: tab's explicit color wins, else group color, else dir default.

- [ ] **Step 1: Failing tests**
```rust
#[test]
fn grouped_tab_inherits_group_color_by_default() {
    let _g = FeatureFlag::GroupedTabs.override_enabled(true);
    let mut ws = test_workspace();
    let gid = { let mut g=TabGroup::new(); g.color = some_group_color(); let id=g.id; ws.tab_groups.insert(id,g); id };
    ws.tabs[0].group_id = Some(gid);
    ws.tabs[0].selected_color = SelectedTabColor::Unset;
    assert_eq!(ws.effective_tab_color(&ws.tabs[0]), ws.tab_groups[&gid].color.resolve(None));
}
#[test]
fn grouped_tab_explicit_color_overrides_group() {
    let _g = FeatureFlag::GroupedTabs.override_enabled(true);
    let mut ws = test_workspace();
    let gid = { let mut g=TabGroup::new(); g.color = some_group_color(); let id=g.id; ws.tab_groups.insert(id,g); id };
    ws.tabs[0].group_id = Some(gid);
    ws.tabs[0].selected_color = some_other_tab_color(); // explicit
    assert_eq!(ws.effective_tab_color(&ws.tabs[0]), ws.tabs[0].selected_color.resolve(ws.tabs[0].default_directory_color));
}
```
> `some_group_color()`/`some_other_tab_color()` construct `SelectedTabColor::Color(...)` with distinct `AnsiColorIdentifier`s — use whatever color constructor existing tests use.

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p warp grouped_tab_inherits_group_color grouped_tab_explicit_color_overrides_group`
Expected: the override test FAILS (today group color always wins).

- [ ] **Step 3: Invert the precedence**

Replace `effective_tab_color` (`~5174`) body:
```rust
fn effective_tab_color(&self, tab: &TabData) -> Option<AnsiColorIdentifier> {
    if let Some(group) = tab.group_id.and_then(|gid| self.tab_groups.get(&gid)) {
        let group_color = group.color.resolve(None);
        // Tab's explicit choice wins; else inherit the group's color; else dir default.
        return tab.selected_color.resolve(group_color.or(tab.default_directory_color));
    }
    tab.color()
}
```
Update the doc comment at `~5170-5173` to state the new precedence.

- [ ] **Step 4: Run to verify pass**

Run: `cargo test -p warp grouped_tab_inherits_group_color grouped_tab_explicit_color_overrides_group` → PASS.

- [ ] **Step 5: Commit**
```bash
git add app/src/workspace/view.rs app/src/workspace/view_tests.rs
git commit -m "feat(workspaces-v2): child tab inherits group color by default, explicit color overrides"
```

---

## Task 8: Persistence — 3 columns, two-pass load, snapshot, ordinal, flag-gate

**Files:**
- Create: `crates/persistence/migrations/2026-06-30-010000_add_workspace_nesting/{up,down}.sql`
- Modify: `crates/persistence/src/schema.rs`, `crates/persistence/src/model.rs`
- Modify: `app/src/persistence/sqlite.rs` (save + two-pass load)
- Modify: `app/src/app_state.rs` (`TabGroupSnapshot`, `TabSnapshot`)
- Modify: `app/src/workspace/view.rs` (snapshot build, restore flag-gate, ordinal source)
- Test: `app/src/persistence/sqlite.rs` tests + view_tests

**Interfaces:**
- Consumes: T1 fields.
- Produces: `TabGroupSnapshot.is_workspace: bool`, `.workspace_id: Option<TabGroupId>`; `TabSnapshot.workspace_id: Option<TabGroupId>`; persisted columns round-trip incl. self-FK.

- [ ] **Step 1: Migration SQL**

`up.sql`:
```sql
ALTER TABLE tab_groups ADD COLUMN is_workspace BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE tab_groups ADD COLUMN workspace_id INTEGER REFERENCES tab_groups(id);
ALTER TABLE tabs ADD COLUMN workspace_id INTEGER REFERENCES tab_groups(id);
```
`down.sql`:
```sql
ALTER TABLE tabs DROP COLUMN workspace_id;
ALTER TABLE tab_groups DROP COLUMN workspace_id;
ALTER TABLE tab_groups DROP COLUMN is_workspace;
```

- [ ] **Step 2: Schema + model**

In `schema.rs`, add to `tab_groups!`: `is_workspace -> Bool,` and `workspace_id -> Nullable<Integer>,`; to `tabs!`: `workspace_id -> Nullable<Integer>,` (as last columns). In `model.rs`, add `is_workspace: bool` + `workspace_id: Option<i32>` to `TabGroup`/`NewTabGroup`, and `workspace_id: Option<i32>` to `Tab`/`NewTab` (last fields). `cargo build -p persistence`.

- [ ] **Step 3: Snapshot struct fields + failing round-trip test**

In `app_state.rs`, add `is_workspace: bool` + `workspace_id: Option<TabGroupId>` to `TabGroupSnapshot`; `workspace_id: Option<TabGroupId>` to `TabSnapshot`. Set `None`/`false` at literals the compiler flags.

Failing test in `sqlite.rs` tests:
```rust
#[test]
fn workspace_nesting_round_trips_with_self_fk() {
    let conn = &mut test_conn(); // mirror the existing sqlite test setup
    // Build a WindowSnapshot whose tab_groups Vec is ordered [G, W] so that G
    // (workspace_id -> W) is a FORWARD self-FK reference (W comes later), which
    // a single-pass load would fail to resolve.
    let w_id = TabGroupId::new();
    let g_id = TabGroupId::new();
    let snapshot = window_snapshot_with_groups(vec![
        // group G belongs to workspace W (forward ref)
        TabGroupSnapshot { id: g_id, name: None, color: SelectedTabColor::Unset,
            collapsed: false, pinned: false, is_workspace: false, workspace_id: Some(w_id) },
        // workspace W
        TabGroupSnapshot { id: w_id, name: Some("W".into()), color: SelectedTabColor::Unset,
            collapsed: false, pinned: false, is_workspace: true, workspace_id: None },
    ], /* one tab T in W and G */ Some((w_id, g_id)));

    persist_window(conn, &snapshot).unwrap();
    let loaded = load_windows(conn).unwrap().remove(0);

    // The loaded group ids are fresh; find them by is_workspace / name.
    let w = loaded.tab_groups.iter().find(|g| g.is_workspace).unwrap();
    let g = loaded.tab_groups.iter().find(|g| !g.is_workspace).unwrap();
    assert_eq!(g.workspace_id, Some(w.id), "forward self-FK resolved to W");
    let t = &loaded.tabs[0];
    assert_eq!(t.workspace_id, Some(w.id), "tab workspace_id resolved");
    assert_eq!(t.group_id, Some(g.id), "tab group_id resolved");
}
```
> Use the real `test_conn()` / `persist_window` / `load_windows` / snapshot-builder names from the existing sqlite test module (mirror the v1 `active_workspace_ordinal_round_trips` test). The forward-ordering of `[G, W]` is the key — it must fail on a single-pass load and pass on two-pass.

- [ ] **Step 4: Run to verify it fails**

Run: `cargo test -p warp workspace_nesting_round_trips_with_self_fk`
Expected: FAIL.

- [ ] **Step 5: Save path**

In the tab_groups insert (`sqlite.rs:~953-969`), map `is_workspace` and resolve `workspace_id` (a `TabGroupId`) to its inserted row id via the `tab_group_row_ids` map (built after all inserts — so resolve `workspace_id` in a second loop / `UPDATE` after the map is complete, mirroring the windows.active_tab_group_id pattern). For `tabs`, set `workspace_id` row id from the same map in the tabs insert.

- [ ] **Step 6: Two-pass load**

In the tab_groups load loop (`sqlite.rs:~2469-2485`): **pass 1** mints all `TabGroupId`s and fully populates `tab_group_id_by_row_id` + sets `is_workspace` on each snapshot; **pass 2** iterates again resolving each group's `workspace_id` self-FK row id via the now-complete map. Resolve `tabs.workspace_id` in the tabs loop (`~2509`) like `tab_group_id`. Do NOT resolve `workspace_id` inside pass 1 (forward references unresolved).

- [ ] **Step 7: Snapshot build + ordinal + restore flag-gate (view.rs)**

- Snapshot build (`~11578`): include `is_workspace` groups and `workspace_id`-referenced groups unconditionally (not only `group_id`-referenced). Set `is_workspace`/`workspace_id` on each `TabGroupSnapshot`, `workspace_id` on each `TabSnapshot`.
- Ordinal (`~11593`): compute the active-workspace ordinal against `ordered_workspace_ids()` (the workspace list), not the `group_id`-referenced snapshot vec.
- Restore (`~3919`): gate `workspace_id` assignment like `group_id` — only when `FeatureFlag::GroupedTabs.is_enabled()` and the referenced group exists in `self.tab_groups`; else `None`. Set `is_workspace` on restored groups.

- [ ] **Step 8: Run to verify pass**

Run: `cargo test -p warp workspace_nesting_round_trips_with_self_fk` → PASS. Then `cargo test -p warp -- persistence` and the v1 ordinal round-trip test → PASS.

- [ ] **Step 9: Commit**
```bash
git add crates/persistence app/src/persistence/sqlite.rs app/src/app_state.rs app/src/workspace/view.rs
git commit -m "feat(workspaces-v2): persist is_workspace + workspace_id with two-pass self-FK load, snapshot, ordinal, flag-gate"
```

---

## Final verification (after all tasks)

- [ ] `cargo build -p warp -p persistence` clean.
- [ ] `cargo test -p warp -p persistence` — all green.
- [ ] `./script/run --features vertical_tabs --features grouped_tabs` — manual AVENGER/DC reference scenario:
  1. ALL: 2 tabs, group → GROUP AVENGER. Create WORKSPACE DC, in it GROUP DC + 3 tabs.
  2. ALL shows ungrouped tabs + GROUP AVENGER + GROUP DC (flat).
  3. WORKSPACE DC shows only GROUP DC + DC's tabs.
  4. Move a tab DC→AVENGER (degroups); move GROUP DC→AVENGER (members ride along).
  5. Recolor a child tab — overrides group color; clear it — back to group color.
  6. Restart → workspaces, groups, memberships, active pill all restore.
- [ ] Flag off (`./script/run` without the features) → stock drawer, no pills.
