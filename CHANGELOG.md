# Changelog

All notable changes to TokenPulse are documented here. Until 1.3.0 the app was
called AI Usage Monitor; the entries below keep that name.

## [1.6.2] — 2027-01-01

### Changed

- No change to the app itself. This version is published to test the in-app update
  from 1.6.1.

## [1.6.1] — 2026-12-31

### Fixed

- The buttons in the title bar of the dashboard (minimize, maximize and close) work
  again. In 1.6.0 they only moved the window.

## [1.6.0] — 2026-12-30

### Changed

- A new dashboard on every page, in light and dark: a grouped menu, a status line,
  charts that show the values under the pointer, and details of a session or a model
  next to its list. It adapts to small windows.
- The Dashboard page has all limits in one short list, the four figures that matter,
  and bars for tokens and costs per day. It lists only the tools you use.
- The dashboard is drawn by the graphics card with GPUI, and no longer with Slint. It
  uses more memory than before while it is open, about 50 MB and 43 MB of graphics
  memory, and gives most of it back when it is closed. In the tray the app uses about
  5 MB.
- The overlay, the taskbar rings and the tray icon use Windows directly.
- A chosen model shows where it was used, and its input, output and cache tokens.

### Added

- Theme styles for the dashboard: Opaque, Acrylic, Mica and Mica Alt, in Settings →
  General. Windows 11 22H2 or newer has all of them, Windows 10 has Opaque and Acrylic.
  Opaque stays the default.
- The licenses of all libraries come with the app: Settings → About.
- `TokenPulse.exe --page models` opens the dashboard at a page.

### Fixed

- When another program asks TokenPulse to close, it ends completely.
- A copy with its own data folder (`AIM_DATA_DIR`) runs next to the installed app.
- It says "1 provider" and "1 request", not "1 providers".
- The status of a tool no longer starts with a stray dot.

## [1.5.0] — 2026-12-29

### Added

- An MCP server: `TokenPulse.exe --mcp` lets AI tools on this PC ask how much of
  their limits is left (`get_limits`) and how much they used (`get_usage`). It only
  reads the local database and has no network access. Settings shows the command
  or the config entry to paste into the AI tool.
- Nine more tools: Gemini CLI, Antigravity, GitHub Copilot CLI, Qwen Code, Kimi
  Code, Cline, Roo Code, Kilo Code and Pi. They save tokens but no limits, so they
  appear in the dashboard, the analytics and the sessions, and not in the rings.
- A notification when a limit is likely to run out before it resets, once per limit
  and period.
- Usage by project on the Analytics page.
- "Most room now" shows which provider has the most left.
- A notification when today's usage is much higher than usual, and a weekly summary.
- Tokens per minute in the info box of a ring.
- An optional keyboard shortcut that shows and hides the overlay.

## [1.3.2] — 2026-12-29

### Fixed

- Upgrading from AI Usage Monitor keeps "Start with Windows". Version 1.3.1 lost
  it; 1.3.2 adds it again if the setting is on.
- Turning the app off in the Task Manager's list of startup apps stays that way.
- If the data of AI Usage Monitor cannot be moved, for example because that app is
  still running, TokenPulse says so instead of starting without any history.
- A Claude Code status line that was set up before the rename keeps working.
- A saved API key that Windows cannot decrypt at the moment stays in the file,
  instead of being removed when another key is saved.
- The switch "Tell me about new versions" shows its new value after a click.

### Changed

- Newer version of the library for Windows functions.

## [1.3.1] — 2026-12-28

### Fixed

- The installer's header and sidebar showed the old name, AI Usage Monitor. They
  now show TokenPulse.

## [1.3.0] — 2026-12-28

The app is now called TokenPulse. Existing data moves to the new folder on the
first start, and the installer removes the old AI Usage Monitor install.

### Added

- A daily check for a newer version on GitHub. When one exists, a banner shows
  it. Settings → General → Updates turns the check off.
- "When will I run out?": an estimate, from recent pace, of whether a limit runs
  out before it resets. It is marked as an estimate and only uses percentages the
  provider reported.
- The app starts with Windows by default on new installs. It starts in the tray.

### Changed

- Usage logs are read faster and with less memory. The taskbar is read less often
  while the PC is idle.
- Releases are built on GitHub, and each installer carries a build attestation
  that shows where it was built.
- The app is renamed to TokenPulse: new names for the app, the installer, the
  executable (tokenpulse.exe), the data folder and the saved keys.

### Fixed

- Secure web requests failed in 1.2.1, so the OpenAI API and Cursor could not be
  read. They work again.


## [1.2.1] — 2026-12-27

### Fixed

- The rings stay visible while the Start menu, the search, the quick settings or
  the task view is open. Windows lifts the taskbar above other apps for that,
  which covered the rings.

### Changed

- Newer versions of the libraries the app is built with.

## [1.2.0] — 2026-12-27

### Added

- Rings on the taskbar, one for each provider: how much of its fullest limit is
  used, its name and what is left. Click a ring to open the details.
- A provider that does not report a limit, such as OpenCode's free models, gets
  an empty ring and the tokens used today instead of a guessed percentage. Its
  ring fills up when the limit is reached and shows when it is back.
- Point at a ring to see every limit of that provider and when it resets.
- The rings only use empty room of the taskbar and never cover a button: the left
  end when the icons are centered, the room next to the clock when they are at
  the left. When many apps are open the names are left out first. Small, vertical
  and automatically hidden taskbars of Windows 10 are supported too.
- Settings > Overlay and the tray menu switch the rings on and off.

### Fixed

- A provider that is switched off disappears from the overlay at once, instead of
  staying there with its last limits.

## [1.1.2] — 2026-12-27

### Fixed

- A provider that was not used lately says "No usage in the last 30 days"
  instead of claiming that nothing was ever recorded.
- The OpenCode details no longer show a wrong number of providers as the account.
- Providers that are switched off no longer say "Last checked just now".

## [1.1.1] — 2026-12-27

### Fixed

- An old Codex session that is archived no longer replaces the newest limit or
  announces a reset that did not happen.
- OpenAI API and Cursor usage is counted once. Rows that were stored repeatedly
  are removed. The OpenAI API page shows its usage instead of 0.
- A setting that is missing after an update no longer resets all the others.
- "Restore a backup" refuses files that are not a backup of this app, and
  backups made by a newer version.
- A file that a reader cannot handle shows up as an error of that provider and
  no longer stops the others.
- Pages stay usable while the app waits for a web service.
- A custom OpenCode folder is also used for Claude's limits, and custom folders
  are watched for changes.
- Corrected built-in prices reach existing installations.
- "Sessions, 24 hours" no longer counts sessions without requests.
- A price needs a model name.
- Uninstalling also removes "Start with Windows".

### Changed

- "Recent collections" lists only runs that found something new or failed, so
  the database stops growing with empty rows.
- Large Claude Code files are no longer read a second time to count their lines.
- Removed unused code, settings and the daily totals table.

## [1.1.0] — 2026-12-27

### Changed

- The app no longer uses Microsoft Edge WebView2. All windows are now native,
  which cuts memory use from about 213 MB to about 10 MB in the tray and 15 MB
  with the dashboard open. The installer removes the old WebView2 files.
- Settings are saved as you change them; there is no Save button any more.
- Closing the dashboard to the tray frees its memory.
- "Restore a backup" opens a file dialog, and saves the current data first.
- Sessions that only repeat the requests of an earlier Claude Code session are no
  longer listed with 0 requests.
- All times are shown in local time.

### Fixed

- "Limit reset" is only announced when a limit really started again, not when a
  provider corrects its reset time.

## [1.0.9] — 2026-12-27

### Fixed

- The OpenCode page includes the Claude requests made through OpenCode. They
  are also listed under Claude Code and count once in the app's totals.
- "Usage remaining" is at the top of the OpenCode page.
- Locally measured consumption says "no price" instead of $0.00 for models
  without a known price.
- The short overlay shows how much is left and when it resets, and grows to fit
  every limit instead of cutting off after the first one.
- A jump past several alert thresholds sends one alert instead of one for each,
  and alerts give the reset time in local time.

### Added

- Claude's 5-hour and weekly limits are read from the figures Claude returns
  with each reply in OpenCode. The status-line bridge is no longer needed for
  this.
- When OpenCode's free usage runs out, the app shows this with the reset time.
  OpenCode does not report how much free usage is left before that point.

## [1.0.8] — 2026-12-27

### Fixed

- Filtering by OpenAI Codex, and its details page, no longer show zero usage.
- Models such as GPT-5.5 and GPT-5.3 Codex have their own names and prices
  instead of all being shown and costed as "GPT-5".
- Prices added for current Claude and GPT models. Models without a known price
  say "no price" instead of $0.00.
- Charts use local time, include days without usage and have readable labels.
- Alert rules, history retention and the cost estimate setting now take effect.
- Opening a session shows its details next to the list instead of far below it,
  and tables are no longer cut off.
- The Claude provider no longer changes its name every few seconds.
- A quota window that has reset is shown as waiting for a new reading, not as
  100% remaining.
- The overlay shows providers with real numbers first, and the Show/Hide overlay
  button follows the real state.
- Provider switches no longer jump back, and saving settings no longer undoes
  overlay changes.
- "Start with Windows" starts in the tray, as described.
- File changes only refresh the tool that changed, and unchanged quota readings
  are no longer stored again on every pass.

### Added

- Prices can be added and removed in Settings → Pricing; existing usage is
  recalculated.

## [1.0.7] — 2026-12-27

### Fixed

- OpenCode usage is tracked again: messages from current OpenCode versions
  were ignored. Token counts are corrected, and requests OpenCode makes through
  Claude Code are counted once, under Claude Code.
- Codex sessions stored as compressed files (`.jsonl.zst`) are now read,
  including the plan and usage limits Codex records.
- Integrations show as active when used in the last 24 hours, along with the
  total number of tracked requests.
- The Claude Code status-line bridge snippet now writes the file the app
  actually reads.
- The overlay's title bar no longer gets cut off in compact mode, and saved
  overlay settings switch once to compact.
- The Show/Hide overlay button now matches the real state, and Diagnostics
  shows the correct version.

## [1.0.0] — 2026-12-25

### Added

- Rust core (`aim-core`): provider adapters for Claude Code, Codex CLI,
  OpenCode (v2/v1 DB + legacy storage), OpenRouter, OpenAI API, Cursor,
  Windsurf, GitHub Copilot and custom OpenAI-compatible endpoints.
- Incremental JSONL reading with byte cursors (partial-line safe, size-capped)
  and SQLite time cursors with dedupe-keyed idempotent persistence.
- Quota evaluation: provider-reported vs estimated vs unavailable states,
  freshness/staleness, reset detection with history, "tightest window"
  selection per provider.
- Daily rollups maintained transactionally (insert-only counting, delta
  application on row enrichment), rebuild command for imports/restores.
- Pricing table with API-equivalent cost estimation; unknown models flagged.
- Notifications: threshold/reset/disconnect/failure/stale rules with cooldowns
  and persisted history.
- Scheduler with interval clamping + exponential backoff, single-flight
  collection, file-watcher debouncing with provider→path mapping.
- DPAPI secret store (Windows) + redaction writer for rolling logs.
- Tauri 2 shell: main window, always-on-top non-activating overlay, tray,
  autostart, toasts, single-instance, close-to-tray, 40 typed IPC commands.
- React frontend: Dashboard, Providers, Models, OpenCode, Analytics, Sessions,
  Alerts, Settings pages + overlay route; theme support; preview-data mode for
  browser-only development; vitest suites for formatting and components.
- `aim-cli` for headless collection/status/doctor/exports during development.
- NSIS installer assets and pure-stdlib icon generator (PNG/ICO/BMP).

### Fixed

- `redact()` could loop forever when the marker immediately preceded the
  replacement (now advances the scan cursor; unit-tested).
- Codex reset windows derived from wall-clock time; now anchored to the
  event's own timestamp.
- OpenCode v2 reader returned zero messages due to a SELECT/destructuring
  column-count mismatch; rows are no longer silently dropped.
- Duplicate usage rows no longer double-count in daily rollups; enrichment
  updates apply exact token deltas instead.
- Model display names: brand casing (`DeepSeek`, `OpenAI`, `xAI`) and
  `:variant` suffixes; original identifiers are never rewritten.
- Test fixtures no longer depend on the wall-calendar date.
