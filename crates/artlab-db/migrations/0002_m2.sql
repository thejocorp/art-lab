-- Art Lab, migration 0002 (M2): look notes, archive, builder steps, 3D models.

ALTER TABLE characters ADD COLUMN look TEXT;
ALTER TABLE assets ADD COLUMN archived_at INTEGER;
CREATE INDEX assets_archived ON assets(archived_at);

-- character_assets gets more roles, the builder step, a label and the step's choice.
CREATE TABLE character_assets_new (
  character_id  TEXT NOT NULL REFERENCES characters(id) ON DELETE CASCADE,
  asset_id      TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
  role          TEXT NOT NULL CHECK (role IN ('reference','generated','canon_face','model3d')),
  step          TEXT,                      -- face | body | pose | NULL
  label         TEXT,                      -- front | side | back | standing | walking | action | sitting | NULL
  chosen        INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (character_id, asset_id)
);
INSERT INTO character_assets_new (character_id, asset_id, role, step, label, chosen)
  SELECT character_id, asset_id, role,
         CASE WHEN role IN ('generated', 'canon_face') THEN 'face' ELSE NULL END,
         NULL,
         CASE WHEN role = 'canon_face' THEN 1 ELSE 0 END
  FROM character_assets;
DROP TABLE character_assets;
ALTER TABLE character_assets_new RENAME TO character_assets;
CREATE INDEX character_assets_asset ON character_assets(asset_id);
