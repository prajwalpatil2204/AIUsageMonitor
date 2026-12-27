-- Migration 0005: remove what nothing reads, and repair repeated API usage.

-- Totals per day, updated with every record but never shown.
DROP TABLE IF EXISTS daily_rollups;

-- Collection runs that neither added anything nor failed.
DELETE FROM sync_history WHERE ok = 1 AND records_added = 0 AND quotas_added = 0;

-- OpenAI API: every read of a growing day was stored as another row. Keep the
-- newest total of each day and model, under the key used from now on.
DELETE FROM usage_records
WHERE tool_id = 'openai-api'
  AND id NOT IN (
      SELECT id FROM (
          SELECT id, MAX(input_tokens + output_tokens + cache_read_tokens)
          FROM usage_records WHERE tool_id = 'openai-api' GROUP BY ts, model_id
      )
  );
UPDATE usage_records
SET dedupe_key = 'openai-api:' || strftime('%s', ts) || ':' || model_id
WHERE tool_id = 'openai-api';

-- Cursor: the key contained the position in the list, which shifts.
DELETE FROM usage_records
WHERE tool_id = 'cursor'
  AND input_tokens + output_tokens + cache_read_tokens + cache_write_tokens > 0
  AND id NOT IN (
      SELECT MIN(id) FROM usage_records WHERE tool_id = 'cursor'
      GROUP BY ts, model_id, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens
  );
UPDATE usage_records
SET dedupe_key = 'cursor:' || ts || ':' || model_id || ':' || input_tokens || ':' || output_tokens || ':' ||
                 cache_read_tokens || ':' || cache_write_tokens
WHERE tool_id = 'cursor'
  AND input_tokens + output_tokens + cache_read_tokens + cache_write_tokens > 0;
