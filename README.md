# AI Usage Monitor

A Windows desktop app that shows how much you are using local AI coding tools —
Claude Code, Codex CLI, OpenCode, Cursor, Windsurf, GitHub Copilot and API
providers — and how close you are to your subscription quota, with an always-on-top
overlay, tray icon and threshold alerts.

**Everything runs locally.** Usage data is read from files and SQLite databases
the tools already write on your machine; secrets are encrypted with Windows DPAPI;
nothing is uploaded anywhere.

## What it does

- **Quota monitoring** — provider-reported quota windows (e.g. Claude 5-hour and
  weekly limits, Codex primary/secondary rate limits) with reset countdowns and
  "tightest window" highlighting.
- **Usage history** — per-request token counts and costs rolled up daily, filterable
  by provider, tool, model and date range.
- **Model directory** — every model you have used, with readable display names,
  families and per-model totals.
- **OpenCode overview** — separate from the CLI tools: sessions, messages and
  per-provider/model attribution read from OpenCode's own database.
- **Analytics** — daily/hourly series, provider and model breakdowns, estimated
  API-equivalent costs (clearly marked as estimates).
- **Alerts** — configurable threshold/reset/disconnect/stale notifications with
  per-rule cooldown, delivered as Windows toast notifications.
- **Overlay** — a small non-activating, click-through-capable window pinned to a
  screen edge, showing live quota for the providers you pick.
- **Tray** — open the dashboard, toggle the overlay, refresh now, start-with-Windows,
  and quit.

## Honesty rules (the core design constraint)

The app **never invents numbers**. Every percentage, cost and token count on
screen is traceable to a source:

| Source label | Meaning |
| --- | --- |
| **Provider-reported** | The provider itself wrote the number (e.g. Codex rate limits in its session log). |
| **Estimated** | Counted locally from message/token data (tokens are real, cost is an estimate). |
| **API-equivalent estimate** | Token counts priced against a local price table. |
| **Not available** | The provider does not report quota to local tools — shown explicitly, never guessed. |

Stale readings are flagged; windows that have reset are shown as "Reset · awaiting
new reading" rather than reusing an expired percentage; secrets never appear in
logs, exports or the database (only a `secret_ref` lookup key is stored).

## Providers

| Provider | Data source | Quota |
| --- | --- | --- |
| Claude Code | `~/.claude/projects/**/*.jsonl` transcripts + statusline bridge | From Claude replies in OpenCode, or via bridge file (Providers → Claude Code → Details) |
| Codex CLI | `~/.codex/sessions/**/rollout-*.jsonl` (`token_count` events) | Provider-reported (primary/secondary windows) |
| OpenCode | `opencode.db` (schema v2/v1) with legacy `storage/` fallback | Not reported — usage only |
| OpenRouter | REST (`/api/v1/keys`, `/api/v1/credits`) with your key | Provider-reported (limits/credits) |
| OpenAI API | Usage + Costs API (admin key) | Rate limits where reported |
| Cursor | Local usage events/spend records | Plan spend, requires configuration |
| Windsurf | Optional `usageUrl` endpoint | Only when configured |
| GitHub Copilot | `api.github.com` premium-request endpoints | Included premium requests/credits |
| Custom OpenAI-compatible | Any `/v1/usage`-style endpoint (`baseUrl`) | As reported |

Disconnected providers keep their collected history (configurable), and the app
tells you when a provider's data has gone stale.

## Building

Requirements: Node 20+, Rust 1.85+, and on Windows the MSVC toolchain plus
WebView2 (pre-installed on Windows 11).

```bash
npm install
npm run build        # typecheck + vite build (frontend)
cargo test -p aim-core
cargo build -p ai-usage-monitor   # desktop shell (Windows; see BUILDING.md for cross-compiling)
```

See [BUILDING.md](docs/BUILDING.md) for the full build, the Windows cross-compile
toolchain and the NSIS installer.

## Repository layout

```
crates/aim-core/      # platform-neutral Rust core (providers, engine, storage, quota, pricing)
crates/aim-cli/       # small CLI over the core for development and debugging
src-tauri/            # Tauri 2 desktop shell (windows, tray, watcher, IPC commands)
src/                  # React + TypeScript frontend (Vite, Tailwind v4, recharts)
docs/                 # architecture, provider notes, building, privacy
```

## Author

Created by Prajwal Patil.

## License

MIT. © 2026 Prajwal Patil.
