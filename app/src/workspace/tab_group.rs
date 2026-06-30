//! Tab group data model. Gated at runtime by `FeatureFlag::GroupedTabs`.

use uuid::Uuid;
use warpui::elements::DraggableState;

use crate::tab::SelectedTabColor;

/// Stable identity for a tab group.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TabGroupId(pub Uuid);

impl TabGroupId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for TabGroupId {
    fn default() -> Self {
        Self::new()
    }
}

/// A named group of tabs in the vertical tabs panel.
/// Member tabs reference their group via `TabData::group_id`.
#[derive(Clone)]
pub struct TabGroup {
    pub id: TabGroupId,
    pub name: Option<String>,
    pub color: SelectedTabColor,
    pub collapsed: bool,
    pub draggable_state: DraggableState,
    /// True when this whole group is pinned to the front of the tab list.
    pub pinned: bool,
    /// True when this TabGroup is a Workspace (renders as a pill), false when it
    /// is an accordion tab-group. Discriminates the two concepts that share this type.
    pub is_workspace: bool,
    /// For a group (is_workspace == false): which workspace it belongs to.
    /// `None` = an ALL-level group. Ignored when is_workspace == true.
    pub workspace_id: Option<TabGroupId>,
}

impl TabGroup {
    /// Creates a new, untitled, expanded tab group with a fresh id.
    pub fn new() -> Self {
        Self {
            id: TabGroupId::new(),
            name: None,
            color: SelectedTabColor::default(),
            collapsed: false,
            draggable_state: Default::default(),
            pinned: false,
            is_workspace: false,
            workspace_id: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_tab_group_defaults_is_workspace_false() {
        let g = TabGroup::new();
        assert!(!g.is_workspace);
        assert_eq!(g.workspace_id, None);
    }
}

impl Default for TabGroup {
    fn default() -> Self {
        Self::new()
    }
}
