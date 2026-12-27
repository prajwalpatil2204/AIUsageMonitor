# Provider integration notes

Exactly where each number comes from, per provider. Paths use the user's home
directory; all paths can be overridden in Settings → Providers or via
`AppSettings` (`claude_dir_override`, `codex_dir_override`, `opencode_dir_override`).

## Claude Code (`claude`)

- **Transcripts**: `~/.claude/projects/<project-slug>/*.jsonl` — one JSON object
  per line per API call. Assistant messages carry `message.usage` with
  `input_tokens`, `output_tokens`, `cache_read_input_tokens`,
  `cache_creation_input_tokens`; `timestamp` is the request time; `sessionId`,
  `cwd`, `version` identify session/project. Read incrementally with byte cursors.
  Requests OpenCode makes by launching Claude Code are written to these same
  transcripts and are counted once, under Claude Code.
- **Quota**: Claude Code does not write subscription quota to disk on its own.
  The app generates a **statusline bridge** snippet (Settings → Providers →
  Claude → “Set up quota reporting”) that adds a tiny script to Claude Code's
  statusline, which writes the JSON file the app reads under its bridge
  directory. The statusline is only rendered when Claude Code runs
  interactively in a terminal, so the bridge does not work when Claude Code is
  driven by OpenCode. Without the bridge file the provider is shown as
  *“Connected — quota not available without the statusline bridge”*, with usage
  still tracked. Emails and account ids found in transcripts are masked
  (`u***@domain`).
- **Plan**: from the bridge payload when present.

## Codex CLI (`openai-codex`)

- **Sessions**: `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl` and compressed
  `rollout-*.jsonl.zst` files; archived sessions are read too.
- **Token events**: `event_msg` payloads of type `token_count` with
  `info.total_token_usage` (running totals; cached input is *included* and split
  out), `info.last_token_usage` (preferred per-request delta) and optional
  `rate_limits` (`primary`/`secondary`, each with `used_percent`,
  `window_minutes`, `resets_at` (unix seconds or RFC3339) or
  `resets_in_seconds` — anchored to the **event** timestamp, not to now).
- **Plan**: `rate_limits.plan_type` (`plus`, `pro`, `team`, `enterprise`).
- **Quota**: provider-reported, both windows, reset countdowns.

## OpenCode (`opencode`)

- **Database**: `opencode.db` in the OpenCode data directory
  (`~/.local/share/opencode` on Linux, `%LOCALAPPDATA%/opencode` on Windows;
  `OPENCODE_DB` env var or settings override wins). Two generations are read:
  - **v2**: `session_v2` + `session_message` (message JSON in `data`, where the
    role is held in the row's `type` column and the payload itself carries
    neither `role` nor `type`; model/provider from
    `data.model.{id,providerID}` or `modelID`/`providerID`, tokens from
    `data.tokens` incl. nested `cache.read`/`cache.write`, reasoning folded into
    output, cost from `data.cost`).
  - **v1**: `message` + `session` tables with the same JSON-in-column shape.
- **Legacy**: pre-1.2 JSON storage under `storage/message/<session>/<msg>.json`
  and `storage/session/...` when no database exists.
- **Locks**: opened read-only; if that fails (WAL lock), a `VACUUM INTO` snapshot
  is taken to a temp file and read instead — OpenCode never notices.
- **Attribution**: every usage record keeps the *upstream* provider (anthropic,
  openrouter, openai, …) while `tool_id` stays `opencode`; the OpenCode page
  aggregates both views. Requests OpenCode routes through Claude Code
  (`claude-agent`) are skipped here while the Claude Code integration is enabled,
  because they are already counted once under Claude Code from its transcripts.
- **Quota**: not reported by OpenCode → always shown as unavailable, never guessed.

## OpenRouter (`openrouter`)

- REST: `GET /api/v1/keys` (key limits/usage) and `GET /api/v1/credits`
  (total/purchased credits) with the user's OpenRouter key from the secret store.
- **Quota**: provider-reported (remaining credits/limit).

## OpenAI API (`openai-api`)

- REST: `/v1/usage?...` and `/v1/costs` with an **admin** key (org-scoped).
- Buckets by day → usage records deduped as `openai-api:{bucket_start}:{model}`.
- Also used for any OpenAI-compatible endpoint via the **Custom endpoint**
  provider (`custom-openai`, `baseUrl` config).

## Cursor (`cursor`)

- Local usage/spend records where present; without a configured key the provider
  shows *Blocked — requires configuration* rather than partial data.

## Windsurf (`windsurf`)

- Optional `usageUrl` endpoint returning usage JSON; without configuration the
  provider is *Blocked*. Nothing is invented from local files.

## GitHub Copilot (`github-copilot`)

- REST: `api.github.com` Copilot usage/billing endpoints
  (`X-GitHub-Api-Version: 2026-03-10`), optionally org-scoped.
- Config: `username`/`organization`, plan allowances
  (`includedPremiumRequests`, `includedCreditsUsd`) → premium-request quota with
  overage marked.
