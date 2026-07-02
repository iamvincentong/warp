use super::*;

#[test]
fn new_tab_group_defaults_is_workspace_false() {
    let g = TabGroup::new();
    assert!(!g.is_workspace);
    assert_eq!(g.workspace_id, None);
}
