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
  transcripts with `entrypoint: "opencode"`. They are stored once, with
  `tool_id = claude-code` and `via_tool_id = opencode`, and listed under both.
- **Quota**: read from one of two places; the most recent reading wins.
  - **OpenCode**: with each finished Claude reply OpenCode stores the limits
    Claude returned (`data.native.rateLimit.unifiedWindows` in `opencode.db`),
    each with the used share (`utilization`, 0 to 1) and `resetsAt`. No setup is
    needed. Not read while the OpenCode integration is disabled.
  - **Statusline bridge**: an optional snippet (Providers → Claude Code →
    Details) makes Claude Code write the same figures to a file. Claude Code
    only renders the statusline when it runs interactively in a terminal.
  Without either, the limits are shown as not available and usage is still
  tracked. Emails and account ids are masked (`u***@domain`).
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
  because they are read from its transcripts. The tool filter also matches
  `via_tool_id`, so they still appear under OpenCode, and unfiltered totals count
  them once.
- **Quota**: OpenCode only reports that free usage has run out
  (`provider.free-limit` with `retryAfterMs`). While that is in force the app
  shows 0% left and the reset time; otherwise it shows the limit as not
  available and never guesses a figure.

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

## Tools without limits

Gemini CLI, Antigravity, GitHub Copilot CLI, Qwen Code, Kimi Code, Cline, Roo Code,
Kilo Code and Pi save the tokens of each request, and nothing about limits. Their
readers are in `crates/aim-core/src/providers/local`, one file per format, with notes
on where the files are and what the counts include. What they share:

- Only counts the tool saved are used. A request without a time or without counts
  is skipped, and a tool that saves no counts (Kiro, Ollama, Aider) is not added.
- Cached tokens are taken out of the input where the tool includes them, and
  reasoning is added to the output where the tool counts it separately.
- A cost is only taken over if the tool saved one. Otherwise the app estimates it
  from the price of the model, as for the other tools.
- Copies of a conversation count once.
- Some tools do not save which service answered. There the company behind the model
  is shown.
- A file is read again only after it changed.
- The variables the tools use to move their files are followed: `GEMINI_CLI_HOME`,
  `COPILOT_HOME`, `QWEN_HOME`, `QWEN_RUNTIME_DIR`, `KIMI_CODE_HOME`,
  `CLINE_DATA_DIR`, `KILO_DB` and `PI_CODING_AGENT_DIR`.
