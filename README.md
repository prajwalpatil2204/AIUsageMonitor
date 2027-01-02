<div align="center">

<img src="crates/aim-app/icons/128x128.png" width="96" alt="TokenPulse logo">

# TokenPulse

**See how much of your AI coding limits is left, right on the Windows taskbar.**

[![Latest release](https://img.shields.io/github/v/release/prajwalpatil2204/TokenPulse)](https://github.com/prajwalpatil2204/TokenPulse/releases/latest)
[![Listed on Rustyard](https://rustyard.store/badge.svg)](https://rustyard.store/apps/tokenpulse/)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

[Website](https://tokenpulse-app.vercel.app/) ·
[Download](https://github.com/prajwalpatil2204/TokenPulse/releases/latest) ·
[Supported tools](#supported-tools) ·
[Privacy](#privacy) ·
[Changelog](CHANGELOG.md)

</div>

TokenPulse is a native Windows app, written in Rust by Prajwal Patil. It reads the
usage data that Claude Code, Codex CLI, OpenCode, Gemini CLI, Cline and other tools
already save on your PC, and shows it on the taskbar, in a small overlay and in a
dashboard. Your usage data is never uploaded.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dashboard-dark.png">
  <img src="docs/images/dashboard-light.png" alt="The dashboard: limits with their reset times, tokens and costs per day">
</picture>

*All pictures show sample data.*

## Features

| | |
| --- | --- |
| **Limits at a glance** | Every limit your tools report, how full it is and when it resets. |
| **Run-out estimate** | Tells you when a limit will probably run out before it resets. |
| **Taskbar rings** | One ring for each provider, filled by its fullest limit. |
| **Overlay** | A small panel above the taskbar that never takes the keyboard focus. |
| **Usage and costs** | Tokens and estimated API costs by day, model, project and session. |
| **Alerts** | Windows notifications for limits, resets, unusual use and lost connections. |
| **MCP server** | Lets your AI tools ask how much is left. Off until you connect one. |
| **Your look** | Light or dark, with an Opaque, Acrylic, Mica or Mica Alt background. |

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/overlay-dark.png">
    <img src="docs/images/overlay-light.png" alt="The overlay with the limits of two providers">
  </picture><br>
  <img src="docs/images/rings.png" alt="The rings on the taskbar">
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/analytics-dark.png">
  <img src="docs/images/analytics-light.png" alt="The Analytics page: tokens and costs per day, by provider and by model">
</picture>

## Memory use

TokenPulse has no browser engine. The dashboard only exists while its window is open.
The overlay, the rings and the tray icon do not need the graphics card. Measured on
one PC with Windows 11:

| | Memory | Graphics memory |
| --- | --- | --- |
| In the tray, with rings and overlay | about 5 MB | none |
| Dashboard open | about 50 MB | about 43 MB |
| Dashboard closed again | about 9 MB | none |

## Installation

1. Download `TokenPulse_<version>_x64-setup.exe` from the
   [latest release](https://github.com/prajwalpatil2204/TokenPulse/releases/latest).
2. Run the installer. It installs for the current user and needs no administrator
   rights.

Requirements: 64-bit Windows 10 or Windows 11. The Acrylic background needs Windows 10
1809 or newer, Mica and Mica Alt need Windows 11 22H2 or newer.

The installer is not code-signed, so Windows SmartScreen may warn that it is from
an unknown publisher. Choose **More info**, then **Run anyway**. Each release lists
the SHA-256 checksum of its installer; compare it with the file you downloaded.

You can also install TokenPulse with [Rustyard](https://rustyard.store/apps/tokenpulse/),
which checks the file before installing it.

### Upgrading from AI Usage Monitor

TokenPulse was called AI Usage Monitor until version 1.3.0. The installer removes
the old installation. On first start the app moves its data folder, database and
saved API keys to the new names. A Claude Code status line set up before the rename
keeps working.

## Connecting AI tools (MCP)

TokenPulse can run as an [MCP](https://modelcontextprotocol.io) server, so that an
AI tool can read your remaining limits and usage.

1. Open **Settings → Providers and data**.
2. Copy the command for Claude Code, or the configuration entry for other tools.
3. Paste it into your AI tool's MCP settings.

The server only reads TokenPulse's local database. It changes nothing and has no
network access.

## Where the numbers come from

TokenPulse does not invent numbers. Every percentage, cost and token count is
traceable to a source, and the app labels each one:

| Label | Meaning |
| --- | --- |
| **Provider-reported** | The provider wrote the number itself, for example Codex rate limits in its session log. |
| **Estimated** | Counted locally from message or token data. Tokens are real; cost is an estimate. |
| **API-equivalent estimate** | Token counts priced against a local price table. |
| **Not available** | The provider does not report quota to local tools. Shown explicitly, never guessed. |

Stale readings are flagged. A window that has reset shows "Reset · awaiting new
reading" instead of reusing an expired percentage. Secrets never appear in logs,
exports or the database; only a lookup key is stored.

## Privacy

Usage data is read from files and SQLite databases that your tools already write
on your machine. Saved API keys are encrypted with Windows DPAPI. Nothing is
uploaded.

The only network traffic is:

- Calls to the providers you configure, to read their usage (for example, the
  OpenAI or OpenRouter APIs), using your own keys.
- A daily check of GitHub for the newest version number. You can turn it off in
  Settings.

See [docs/PRIVACY.md](docs/PRIVACY.md) for details.

## Supported tools

### Quota providers

These report limits, shown in the rings and the overlay.

| Provider | Data source | Quota |
| --- | --- | --- |
| Claude Code | `~/.claude/projects/**/*.jsonl` transcripts and the statusline bridge | From Claude replies in OpenCode, or the bridge file |
| Codex CLI | `~/.codex/sessions/**/rollout-*.jsonl` (`token_count` events) | Provider-reported primary and secondary windows |
| OpenCode | `opencode.db` (schema v1 and v2), with a fallback to the legacy `storage/` folder | Limits of the providers used; for free models, only once a limit is reached |
| OpenRouter | REST API (`/api/v1/keys`, `/api/v1/credits`) with your key | Provider-reported limits and credits |
| OpenAI API | Usage and Costs API with an admin key | Rate limits where reported |
| Cursor | Local usage events and spend records | Plan spend; needs configuration |
| Windsurf | Optional `usageUrl` endpoint | Only when configured |
| GitHub Copilot | `api.github.com` premium-request endpoints | Included premium requests and credits |
| Custom OpenAI-compatible | Any usage endpoint you set as `baseUrl` | As reported |

### Token-only tools

These save token counts for each request but no limits. They appear in the
dashboard, analytics and sessions, but not in the rings.

| Tool | Data source |
| --- | --- |
| Gemini CLI | `~/.gemini/tmp/*/chats` |
| Antigravity | Conversation databases under `~/.gemini` |
| GitHub Copilot CLI | `~/.copilot/session-state` |
| Qwen Code | `~/.qwen/projects/*/chats` |
| Kimi Code and Kimi CLI | `~/.kimi-code/sessions`, `~/.kimi/sessions` |
| Cline | Tasks in VS Code, Cursor, Windsurf and VSCodium, and `~/.cline/data` |
| Roo Code | Tasks in VS Code, Cursor, Windsurf and VSCodium |
| Kilo Code | `~/.local/share/kilo/kilo.db` |
| Pi | `~/.pi/agent/sessions` |

Disconnected providers keep their history (configurable), and the app shows when
a provider's data has gone stale.

## Building from source

Requirements: Windows 10 or 11, and Rust 1.95 or newer with the MSVC toolchain.

```powershell
cargo test --workspace
cargo build --release -p tokenpulse   # target\release\tokenpulse.exe
```

To run a build without touching your own data, point it at another folder. It can
run next to the installed app:

```powershell
$env:AIM_DATA_DIR = "C:\Temp\aim-test"
cargo run -p tokenpulse
```

The installer and the release process are described in
[docs/BUILDING.md](docs/BUILDING.md).

## Project layout

```
crates/aim-core/   providers, engine, storage, limits, prices (no interface)
crates/aim-app/    Windows app: interface (src/ui), overlay, tray, installer
crates/aim-cli/    command-line tool over the core
docs/              providers, building, privacy, pictures
vendor/            the Direct3D renderer of GPUI, changed to use less memory
```

## Documentation

- [Providers](docs/PROVIDERS.md)
- [Building](docs/BUILDING.md)
- [Privacy](docs/PRIVACY.md)
- [Changelog](CHANGELOG.md)

## License

TokenPulse is released under the [MIT License](LICENSE).

Copyright © 2026 Prajwal Patil.

The dashboard is drawn with [GPUI](https://gpui.rs) by Zed Industries, used
under the Apache License 2.0. The installer adds `licenses.html` with the licenses
of all libraries, which **Settings → About** opens.
