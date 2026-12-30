# Privacy

TokenPulse is local-first. Concretely:

**Reads (your machine only)**

- Claude Code transcripts, Codex session logs, OpenCode's database/storage, and the
  files of the other tools listed in the README — whichever providers you enable.
  Of a conversation only the numbers, the model, the time, the title and the
  project folder are used.

**Writes (your machine only)**

- `%LOCALAPPDATA%\TokenPulse\tokenpulse.db` — all collected usage and settings.
- `%LOCALAPPDATA%\TokenPulse\secrets.dpapi` — API keys, encrypted with DPAPI in
  the user's scope. The database itself only stores a non-secret reference key.
- `%LOCALAPPDATA%\TokenPulse\logs\` — rolling, redacted log files.

**Network**

- Only provider API endpoints you configured (OpenRouter, OpenAI, GitHub, custom
  endpoints), using your stored keys. Usage is reported to you only.
- Once a day, GitHub's public release page of this app, to learn the newest version
  number. The request contains nothing about you or your usage; as with every web
  request, GitHub sees your IP address. Turn it off in Settings, General, Updates.

**Your AI tools**

- Only if you connect one yourself (Settings, Providers and data): it starts
  `TokenPulse.exe --mcp` and can read your limits, token counts, model names and
  project folder names. What it reads becomes part of its conversation, so it goes
  to the company behind that tool. It cannot change anything.

**Never**

- No telemetry, no crash reporting, no analytics, no accounts.
- Secrets never appear in logs, exports or the database. Log lines and JSON
  blobs are redacted (bearer tokens, `sk-…`, `ghp_…`, `api_key=`, JSON
  credential fields) before being written.

**You stay in control**

- Export data to JSON/CSV from Settings; back up/restore the database with one
  click; retention windows (or "keep forever") are yours to set; disable any
  provider to stop reading its data entirely.
