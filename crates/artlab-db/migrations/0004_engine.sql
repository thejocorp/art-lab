-- Art Lab, migration 0004 (M3): the engine the card was opened for. Additive only.
-- Rows from before mean ComfyUI, the only engine the card was ever opened for.
ALTER TABLE gpu_lease ADD COLUMN engine TEXT NOT NULL DEFAULT 'comfyui';
