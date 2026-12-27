-- Migration 0004 - remember which application a request was made from when a
-- different one recorded it: OpenCode drives Claude through Claude Code.

ALTER TABLE usage_records ADD COLUMN via_tool_id TEXT;

-- Read the Claude Code transcripts once more so stored requests get the mark.
-- Requests keep their dedupe key, so nothing is counted twice.
DELETE FROM source_cursors WHERE path LIKE '%projects%.jsonl';

-- Placeholder window without any figures, replaced by the "Free models" window.
DELETE FROM quota_snapshots WHERE window_id IN (
    SELECT id FROM quota_windows WHERE provider_id = 'opencode' AND label = 'Provider usage');
DELETE FROM quota_windows WHERE provider_id = 'opencode' AND label = 'Provider usage';
