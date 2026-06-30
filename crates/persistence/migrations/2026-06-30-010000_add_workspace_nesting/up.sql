ALTER TABLE tab_groups ADD COLUMN is_workspace BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE tab_groups ADD COLUMN workspace_id INTEGER REFERENCES tab_groups(id);
ALTER TABLE tabs ADD COLUMN workspace_id INTEGER REFERENCES tab_groups(id);
