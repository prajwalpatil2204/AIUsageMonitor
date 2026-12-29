# TokenPulse

[![GitHub release](https://img.shields.io/github/v/release/prajwalpatil2204/TokenPulse)](https://github.com/prajwalpatil2204/TokenPulse/releases/latest)
[![Listed on Rustyard](https://rustyard.store/badge.svg)](https://rustyard.store/apps/tokenpulse/)

A Windows desktop app that shows how much you are using local AI coding tools —
Claude Code, Codex CLI, OpenCode, Gemini CLI, Antigravity, Cline, Cursor, GitHub
Copilot and more — and how close you are to your subscription quota, with rings on the
taskbar, an always-on-top overlay, tray icon and threshold alerts.

**Everything runs locally.** Usage data is read from files and SQLite databases
the tools already write on your machine; secrets are encrypted with Windows DPAPI;
nothing is uploaded anywhere. Once a day the app asks GitHub for its newest version
number; you can turn that off in Settings.

## Download

Get the installer from the
[latest release](https://github.com/prajwalpatil2204/TokenPulse/releases/latest)
and run it. It works on 64-bit Windows 10 and 11, installs for the current user and
needs no administrator rights.

The installer is not signed, so Windows may say "Windows protected your PC". Choose
**More info**, then **Run anyway**. The release page lists the SHA-256 of the file.

## Upgrading from AI Usage Monitor

TokenPulse was called AI Usage Monitor until version 1.3.0. The installer removes
the old install, and the app moves its data folder, database and saved API keys
to the new names on first start. A Claude Code
status line that you set up before keeps working.

## What it does

- **Quota monitoring** — provider-reported quota windows (e.g. Claude 5-hour and
  weekly limits, Codex primary/secondary rate limits) with reset countdowns and
  "tightest window" highlighting.
- **"When will I run out?"** — an estimate, from your recent pace, of whether a
  limit runs out before it resets. It is marked as an estimate and only made from
  percentages the provider reported.
- **Usage history** — per-request token counts and costs rolled up daily, filterable
  by provider, tool, model and date range.
- **Model directory** — every model you have used, with readable display names,
  families and per-model totals.
- **OpenCode overview** — what is left of each limit, usage per provider and
  model, and sessions, read from OpenCode's own database.
- **Analytics** — daily/hourly series, provider and model breakdowns, estimated
  API-equivalent costs (clearly marked as estimates).
- **Alerts** — configurable threshold/reset/disconnect/stale notifications with
  per-rule cooldown, delivered as Windows toast notifications.
- **Overlay** — a small window above the taskbar that never takes the keyboard
  focus and shows what is left of each limit, for the providers you pick.
- **Taskbar rings** — one ring for each provider on the taskbar itself, filled by
  how much of its fullest limit is used. A provider that does not report a limit
  gets an empty ring and the tokens used today, never a guessed percentage.
- **For your AI tools** — an MCP server that Claude Code, Cursor and others can ask
  how much of each limit is left. It is off until you connect a tool: Settings,
  Data sources has the text to paste.
- **Tray** — open the dashboard, toggle the overlay and the rings, refresh now, start-with-Windows,
  and quit. New installs start with Windows and open in the tray; Settings turns
  that off.

It is a native app without a browser engine: about 10 MB of memory in the tray,
and about 15 MB with the dashboard open.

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
| OpenCode | `opencode.db` (schema v2/v1) with legacy `storage/` fallback | Limits of the providers used; for free models only once the limit is reached |
| OpenRouter | REST (`/api/v1/keys`, `/api/v1/credits`) with your key | Provider-reported (limits/credits) |
| OpenAI API | Usage + Costs API (admin key) | Rate limits where reported |
| Cursor | Local usage events/spend records | Plan spend, requires configuration |
| Windsurf | Optional `usageUrl` endpoint | Only when configured |
| GitHub Copilot | `api.github.com` premium-request endpoints | Included premium requests/credits |
| Custom OpenAI-compatible | Any `/v1/usage`-style endpoint (`baseUrl`) | As reported |

These tools save how many tokens each request used, but no limits. They appear in
the dashboard, the analytics and the sessions, and not in the rings:

| Tool | Data source |
| --- | --- |
| Gemini CLI | `~/.gemini/tmp/*/chats` |
| Antigravity | Conversation databases under `~/.gemini` |
| GitHub Copilot CLI | `~/.copilot/session-state` |
| Qwen Code | `~/.qwen/projects/*/chats` |
| Kimi Code, Kimi CLI | `~/.kimi-code/sessions`, `~/.kimi/sessions` |
| Cline | Tasks in VS Code, Cursor, Windsurf and VSCodium, and `~/.cline/data` |
| Roo Code | Tasks in VS Code, Cursor, Windsurf and VSCodium |
| Kilo Code | `~/.local/share/kilo/kilo.db` |
| Pi | `~/.pi/agent/sessions` |

Disconnected providers keep their collected history (configurable), and the app
tells you when a provider's data has gone stale.

## Building

Requirements: Windows and Rust 1.95 or newer.

```powershell
cargo test --workspace
cargo build --release -p tokenpulse
```

See [BUILDING.md](docs/BUILDING.md) for the installer, the CLI and testing with
separate data.

## Repository layout

```
crates/aim-core/   # providers, engine, storage, limits, prices; no interface
crates/aim-app/    # Windows app: interface (ui/*.slint), overlay, tray, installer
crates/aim-cli/    # small command line tool over the core
docs/              # providers, building, privacy
```

## Author

Created by Prajwal Patil.

## License

[MIT](LICENSE). © 2026 Prajwal Patil.

The interface is made with [Slint](https://slint.dev), used under its
royalty-free license.
