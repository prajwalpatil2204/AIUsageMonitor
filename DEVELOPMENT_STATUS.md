# Development status

Updated: 2026-12-31, version 1.6.1

## State

- The app is native. GPUI draws the dashboard; the overlay, the taskbar rings and
  the tray icon use Windows directly and need no graphics card. Slint, which drew
  everything until 1.5.0, is gone.
- `cargo test --workspace` covers collectors, limits, prices, storage, alerts,
  number and time formats, chart curves, table paging and every settings row.
- GitHub Actions runs the tests, starts every page, and builds the exe and the
  installer.

## Known limits of the data

- OpenCode does not report how much free usage is left, only that the limit is
  reached and when it resets.
- Codex writes its limits only when it is used. After a reset the app waits for
  the next reading instead of showing 100%.
- Cursor, Windsurf, GitHub Copilot, OpenRouter, the OpenAI API and custom
  endpoints need your own configuration and are off until then.

## Not covered by automated tests

- Windows behaviour: tray menu, overlay on several monitors, autostart and
  notifications. Check these by hand before a release.
