-- Migration 0003 - saved settings from before 1.0.6 pinned the old full-size
-- overlay default. Flip compact back on without touching any other setting,
-- and leave invalid or non-object settings untouched.

UPDATE application_settings
SET value = json_set(value, '$.overlay.compact', json('true'))
WHERE key = 'app.settings.v1'
  AND CASE WHEN json_valid(value) THEN json_type(value, '$.overlay') = 'object' ELSE 0 END;
