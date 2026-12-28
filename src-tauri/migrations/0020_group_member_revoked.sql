-- MISSION-181: a removed member is remembered locally (soft delete) instead of
-- the row disappearing, so a stale state-document announcement can never add
-- them back into `group_member`.
ALTER TABLE group_member ADD COLUMN removed_at TEXT;

CREATE INDEX idx_group_member_removed ON group_member(group_id, removed_at);
