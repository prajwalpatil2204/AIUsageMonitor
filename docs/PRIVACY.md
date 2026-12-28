# Privacy

AI Usage Monitor is local-first. Concretely:

**Reads (your machine only)**

- Claude Code transcripts, Codex session logs, OpenCode's database/storage,
  Cursor/Windsurf local records — whichever providers you enable.

**Writes (your machine only)**

- `%LOCALAPPDATA%\AIUsageMonitor\ai-usage-monitor.db` — all collected usage and settings.
- `%LOCALAPPDATA%\AIUsageMonitor\secrets.dpapi` — API keys, encrypted with DPAPI in
  the user's scope. The database itself only stores a non-secret reference key.
- `%LOCALAPPDATA%\AIUsageMonitor\logs\` — rolling, redacted log files.

**Network**

- Only provider API endpoints you configured (OpenRouter, OpenAI, GitHub, custom
  endpoints), using your stored keys. Usage is reported to you only.
- Once a day, GitHub's public release page of this app, to learn the newest version
  number. The request contains nothing about you or your usage; as with every web
  request, GitHub sees your IP address. Turn it off in Settings, General, Updates.

**Never**

- No telemetry, no crash reporting, no analytics, no accounts.
- Secrets never appear in logs, exports or the database. Log lines and JSON
  blobs are redacted (bearer tokens, `sk-…`, `ghp_…`, `api_key=`, JSON
  credential fields) before being written.

**You stay in control**

- Export data to JSON/CSV from Settings; back up/restore the database with one
  click; retention windows (or "keep forever") are yours to set; disable any
  provider to stop reading its data entirely.
