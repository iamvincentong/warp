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
  that belongs to a different workspace. **Enforcement is enumerated, not
  blanket** — see "Invariant enforcement points" below; the central chokepoint
  is `assign_tab_to_group` (`view.rs:7561`), which today validates only group
  existence and must be extended.
- **Storage retains v1's group contiguity** (correction to an earlier draft): a
  *group's* member tabs remain a contiguous run in the Vec, because the shipped
  drag hops a tab into the group's contiguous block
  (`hop_tab_to_index`, `view.rs:28382-28389`) and the accordion renders a
  contiguous `take_while` run (`vertical_tabs.rs:2076-2085`). v2 does **not**
  remove this. What v2 adds is a *workspace* filter layer (`workspace_id`) on top
  — `workspace_id` is a pure label (no contiguity requirement of its own), but
  `group_id` keeps its existing contiguity behavior. "Loose storage" applies only
  to the workspace axis, not the group axis.

### Invariant enforcement points (explicit)

The cross-membership invariant must be enforced/maintained at each of:
1. `assign_tab_to_group` (`view.rs:7561`) — when setting `group_id`, also set the
   tab's `workspace_id` to the target group's `workspace_id` (a tab joining a
   group adopts that group's workspace). Setting `group_id = None` leaves
   `workspace_id` unchanged.
2. **Move tab → workspace** — sets `workspace_id`, clears `group_id` (no group to
   conflict with).
3. **Move group → workspace** — sets the group's `workspace_id` and every member
   tab's `workspace_id` to the same value (members keep `group_id`; invariant
   preserved because group and members move together).
4. **Drag** (ALL view) — the guard rejects any drop that would set `group_id` to
   a group whose `workspace_id != tab.workspace_id` (see Drag).
5. **Delete workspace** — clears `workspace_id` on its tabs *and* its groups to
   `None` together (both fall to ALL-level; invariant preserved).
6. **Persistence load** — after restore, any tab whose restored `group_id` points
   to a group with a mismatched `workspace_id` is repaired (drop the `group_id`),
   defending against legacy/corrupt rows.

## Migration: v1 stores workspace membership AS `group_id`

This is the largest and most error-prone part of v2, and the original draft
under-counted it. In v1 a tab's **workspace membership is its `group_id`**
(`active_workspace_id` is itself a `TabGroupId`, and a tab is "in" the active
workspace when `tab.group_id == active_workspace_id`). v2 introduces a distinct
`workspace_id`; **every site that reads `group_id` as workspace membership must be
migrated to `workspace_id`.** The enumerated sites (verified in code):

1. **Keep predicate** (`vertical_tabs.rs:1911`): today
   `active_ws.map_or(true, |id| tab.group_id == Some(id))`.
   → `... tab.workspace_id == Some(id)`.
2. **Filtered-drop members builder** (`view.rs:28589`): derives the active
   workspace's member set via `t.group_id == Some(active_workspace_id)`.
   → `t.workspace_id == Some(active_workspace_id)`.
3. **New-tab join** (`new_tab_index_and_group`, `view.rs:~12603`): currently
   returns `active_workspace_id` AS the new tab's `group_id`. → must return a
   `(insert_idx, workspace_id, group_id)` triple: in pill view
   `workspace_id = Some(active)`, `group_id = None`; in ALL fall back to the
   focused tab's `group_id` for grouping and `workspace_id = None`.
   **All SEVEN consumers destructure the return** and must be updated to the
   triple (a missed one is a compile error): `8551`, `8742`, `8808`, `12681`
   (the self-recursive default-path call), `12888`, `12940`, `16515`
   (`add_tab_from_existing_pane` / split-pane paths). Each threads the new
   `workspace_id` onto the created `TabData`.
   **Pill-view insert position:** the current `AfterAllTabs` path computes
   `insert_idx` via `index_after_group(active_group_id)` (scans a group's member
   block). In v2 pill view the new tab has `group_id = None`, so there is no group
   block — instead scan for the **last tab with `workspace_id == Some(active)`**
   and insert after it (the workspace-member analogue). For the loose workspace
   axis the new tab lands at the end of the workspace's filtered run.
4. **`ordered_workspace_ids()`** (`view.rs:7116`): enumerates *all* `tab_groups`
   as pills and sorts by `group_id`-first-member position. → filter to
   `is_workspace == true`; order by a workspace-stable key (e.g. creation order
   or `workspace_id` first-member) that does **not** assume a tab carries
   `group_id == workspace_id` (no v2 tab does).
5. **`delete_workspace`** (`view.rs:7091`): filters members by
   `t.group_id == Some(id)` and unassigns `group_id`. → must clear
   `t.workspace_id` (and member groups' `workspace_id`) instead (see Operations).
6. **`new_workspace`** (`view.rs:7080`): identical to `create_new_tab_group`
   today. → set `is_workspace = true`.
7. **Snapshot filter** (`app_state.rs` / save path): serializes only `tab_groups`
   referenced by some tab's `group_id`. v2 `is_workspace` groups are referenced
   via `workspace_id`, not `group_id`, so they'd be dropped. → include
   `is_workspace` groups and `workspace_id`-referenced groups unconditionally.
8. **Active-workspace ordinal** (v1 persistence): the ordinal is a position within
   the `group_id`-referenced snapshot vec, which excludes `is_workspace` pills →
   `position()` yields `None` and the active pill never restores. → compute the
   ordinal against the full ordered-workspace list (item 4), independent of the
   `group_id` reference filter.

The plan must treat these as explicit, individually-tested migration steps. A
missed site silently reintroduces the v1 collision.

## Views & rendering

`app/src/workspace/view/vertical_tabs.rs`.

- **Pill strip:** renders only `TabGroup`s with `is_workspace == true`, in
  canonical order. Requires migrating `ordered_workspace_ids()` (Migration §4):
  filter to `is_workspace == true` and order by a workspace-stable key (not the
  v1 `group_id`-first-member sort, which assumed `group_id == workspace_id`).
  `ALL` first, then workspace pills, then `+`.
- **Workspace pill active (DC):** drawer shows tabs with `workspace_id == DC`.
  Among them, groups with `workspace_id == DC` render as collapsible accordion
  sections (existing accordion), with DC's ungrouped tabs alongside. The
  filtered-drop remap (v1 T6, `neighbor_global_index`) handles reorder.
- **ALL active:** shows **every** tab; **every** group (any `workspace_id`)
  renders as a flat accordion section — no workspace distinction. Firehose.
- **Empty workspace:** empty filtered list; new tabs created while it's active
  get `workspace_id` set (see Operations) so they appear.

Filtering predicates (these are migrations of the v1 `group_id` predicate, not
no-ops — see Migration §1):
- Pill view DC: keep predicate becomes `tab.workspace_id == Some(DC)`.
- ALL: no `workspace_id` filter (all tabs); the accordion renders by `group_id`
  via the existing contiguous `take_while` scan (`vertical_tabs.rs:2076`) — that
  scan needs **no** change, since groups already render by `group_id` alone, so
  ALL-level and workspace groups both appear in ALL. Only the keep predicate
  (workspace filter) changes.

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
- The v1 ALL drag guard **must be re-signed, not repurposed in place.** v1's
  `ws_drag_rejected(source_group: Option<TabGroupId>, would_change_membership:
  bool)` (`view.rs:7066`) (a) early-returns when `active_workspace_id.is_some()`,
  (b) detects "is a workspace" via a pinned/collapsed heuristic, and (c) has **no
  access to the target group or the dragged tab's `workspace_id`** — so it
  cannot express the v2 check. The new signature must take the **resolved target
  group** (or its `workspace_id`) and the **dragged tab's `workspace_id`**:
  ```rust
  fn ws_drag_rejected(
      &self,
      tab_workspace_id: Option<TabGroupId>,
      target_group_id: Option<TabGroupId>, // the group the drop would join, or None
  ) -> bool
  ```
  Reject when the target group exists and its `workspace_id != tab_workspace_id`.
  Remove the `active_workspace_id.is_some()` short-circuit (the check applies in
  both ALL and pill views now) and replace the pinned/collapsed heuristic with the
  new `is_workspace` flag where "is this a workspace" is needed.
  **There are TWO call sites, both passing the old 2-arg signature — both change:**
  - **Grouping path** (`view.rs:~28350`): the resolved target group is in scope as
    `expanded_target: Option<TabGroupId>`, and the dragged tab's workspace is
    `self.tabs[current_index].workspace_id` — pass both.
  - **Swap/reorder path** (`view.rs:~28447`): target is the neighbor tab's group;
    pass `self.tabs[current_index].workspace_id` and the neighbor's `group_id` as
    `target_group_id`.
  Both sites have the needed values in scope (verified), so the re-sign is
  satisfiable without new plumbing beyond the argument change.

**Delete workspace (non-destructive):** v1's `delete_workspace` (`view.rs:7091`)
filters members by `t.group_id == Some(id)` and clears `group_id` — that is the
v1 group-as-workspace semantics and must be **rewritten** (Migration §5): clear
`t.workspace_id` (not `group_id`) on tabs with `workspace_id == id` → `None`
(fall to ALL, keeping any `group_id`); set `workspace_id = None` on groups with
`workspace_id == id` (become ALL-level, keep `group_id`). The workspace
`TabGroup` row is removed. If it was the active pill, reset active to ALL
(`None`). Nothing is closed. (Note: a tab keeps its `group_id` here, and its
group also fell to ALL-level, so the invariant — both now `workspace_id = None` —
holds.)

**Delete group:** existing behavior — members `group_id = None`, group row
removed.

## Persistence

Schema `crates/persistence/src/schema.rs`; writer/reader `app/src/persistence/sqlite.rs`.

Migrations (one combined migration dir is fine):
- `tab_groups` += `is_workspace BOOLEAN NOT NULL DEFAULT FALSE`
- `tab_groups` += `workspace_id INTEGER NULL REFERENCES tab_groups(id)`
- `tabs` += `workspace_id INTEGER NULL REFERENCES tab_groups(id)`

Both `workspace_id` columns store a referenced `tab_groups` **DB row id**.

**Self-FK forward-reference (the new wrinkle — requires a two-pass load).** On
load (`sqlite.rs:~2470`) the `row_id → TabGroupId` map is built **incrementally
inside the tab_groups loop**, so a group whose `workspace_id` points at a
*later* `tab_groups` row is a forward reference not yet in the map. The v1
`tabs.tab_group_id` path works only because it resolves in a **separate** tabs
loop that runs after the tab_groups loop completes (`sqlite.rs:~2509`). For
`tab_groups.workspace_id` we must do the same: **two passes over tab_groups** —
pass 1 mints all `TabGroupId`s and fully populates the map; pass 2 resolves each
group's `workspace_id` self-FK via the now-complete map. `tabs.workspace_id`
resolves in the tabs loop like `tab_group_id` does (map already complete). Do
**not** assume single-pass resolution.

**Flag-gate `tabs.workspace_id` restore identically to `group_id`** (v1 gates
`group_id` at `view.rs:3919-3921`): only assign a restored
`saved_tab.workspace_id` when `FeatureFlag::GroupedTabs.is_enabled()` AND the
referenced workspace group exists in `self.tab_groups`; otherwise force
`workspace_id = None`. Without this, a flag-off session carries stale
`workspace_id` and breaks the "stock behavior when off" guarantee.

**Snapshot must serialize `is_workspace` groups** (Migration §7): the v1 save
filter keeps only `group_id`-referenced groups; `is_workspace` pills (referenced
via `workspace_id`, not `group_id`) would be dropped. Include `is_workspace`
groups and `workspace_id`-referenced groups unconditionally.

**Active-workspace ordinal** (Migration §8): compute against the full
ordered-workspace list, not the `group_id`-referenced snapshot vec, or the active
pill never restores. The v1 `windows.active_tab_group_id` column stays; only the
ordinal *computation source* changes.

`WindowSnapshot`/`TabGroupSnapshot`/`TabSnapshot` (`app/src/app_state.rs`) gain
the matching in-memory fields (`is_workspace`, `workspace_id`).

## Child-tab color override

**The change is in `effective_tab_color` (`view.rs:5174`) — the existing
group-aware resolver — and it INVERTS the current precedence.** This is exactly
the bug the user reported (a grouped child tab is forced to the group color, no
override). Today it does `group.color.resolve(None)` for a grouped tab, which
makes the **group color win and ignores the tab's own color** (the doc comment at
`5170-5173` says so). `tab.rs` `resolve()`/`color()` (`tab.rs:102`/`191`) lack
group access and stay unchanged — the inheritance must live in this one
group-aware function (called from `TabComponent::new`, `~19881`/`~20259`). Do
**not** also edit `vertical_tabs.rs` color — one resolver, to avoid divergence.

New behavior (group color is the *default*, tab can override):
```rust
fn effective_tab_color(&self, tab: &TabData) -> Option<AnsiColorIdentifier> {
    if let Some(group) = tab.group_id.and_then(|gid| self.tab_groups.get(&gid)) {
        let group_color = group.color.resolve(None);
        // explicit tab color wins; else inherit group color; else dir default
        return tab.selected_color.resolve(group_color.or(tab.default_directory_color));
    }
    tab.color()
}
```
Precedence: explicit `tab.selected_color` (`Color`/`Cleared`) → else group color
→ else `default_directory_color`. Update the `5170-5173` doc comment to match.
The existing per-tab color menu item already sets `selected_color`, so override is
reachable; this only changes the default from "forced group color" to "inherited,
overridable."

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
  group kebab "Move group to workspace" item.
- `app/src/workspace/view.rs` `effective_tab_color` (`5174`) — child-tab color
  inheritance with override (the single group-aware color resolver).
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
- color (`effective_tab_color`, view.rs:5174): grouped tab with `Unset`
  `selected_color` resolves to the GROUP color; a grouped tab with an explicit
  `selected_color` shows THAT (override wins — the inverted precedence, the
  reported-bug fix); ungrouped tab falls to `default_directory_color`.
- persistence round-trip: `is_workspace` + both `workspace_id` columns survive
  save/load via the remap.
- **self-FK two-pass load:** a group whose `workspace_id` references a
  later-inserted `tab_groups` row (forward reference) resolves correctly to the
  right workspace after load (the test must order rows so the FK points forward).
- **`is_workspace` group serialized:** a workspace with zero `group_id`-member
  tabs still survives save/load (not dropped by the snapshot filter).
- **active-pill restore:** create workspaces, select one, save/load → the active
  pill restores (ordinal computed against the workspace list, not group_id refs).
- **flag-off stock behavior:** with `GroupedTabs` disabled, a snapshot carrying
  `workspace_id` restores with `workspace_id = None` (no filtering, stock drawer).
- **`assign_tab_to_group` invariant:** assigning a tab to a group sets the tab's
  `workspace_id` to the group's `workspace_id`; assigning to a group of a
  different workspace either adopts the group's workspace or is rejected per the
  guard — assert the invariant holds after the call.
- **drag guard signature:** `ws_drag_rejected(tab_workspace_id, target_group_id)`
  rejects a drop onto a group whose `workspace_id` differs; allows same-workspace
  and `None`-target drops. (Helper-level test, per harness limits.)
- **new_tab_index_and_group triple:** in pill view returns
  `workspace_id=Some(active), group_id=None`; in ALL returns `workspace_id=None`
  and inherits the focused tab's `group_id`.

Manual (`./script/run --features vertical_tabs --features grouped_tabs`): run the
AVENGER/DC reference scenario end to end; move a tab and a group across
workspaces; recolor a child tab; restart and confirm everything restores.

## Non-goals (YAGNI)

- Groups nested inside groups (still one group level inside a workspace).
- ALL rendered as per-workspace sections (ALL is a flat aggregate — decided).
- Cross-workspace drag (workspace moves are menu-only — decided).
- Per-workspace separate tab-order storage (loose Vec + sorted display).
