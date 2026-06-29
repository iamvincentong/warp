ALTER TABLE windows ADD COLUMN active_tab_group_id INTEGER REFERENCES tab_groups(id);
