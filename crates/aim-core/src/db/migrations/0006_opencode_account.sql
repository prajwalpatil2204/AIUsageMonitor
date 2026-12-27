-- Migration 0006: OpenCode has no account. Earlier versions stored the number of
-- providers in the newest read there, which was shown as if it were the total.
UPDATE integration_configurations SET account_label = NULL WHERE provider_id = 'opencode';
DELETE FROM accounts WHERE provider_id = 'opencode';
