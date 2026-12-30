# gpui_renderer_d3d11, changed for TokenPulse

This is version 0.3.0 of `gpui_renderer_d3d11` by Zed Industries, under the Apache
License 2.0 (`LICENSE-APACHE`). Three places differ, to use less memory. Each has a
comment that starts with `TokenPulse:`.

- The graphics driver starts no worker threads (`directx_devices.rs`).
- The window has two buffers instead of three (`directx_renderer.rs`).
- Texture sheets are 512 pixels wide instead of 1024 (`directx_atlas.rs`).

When GPUI is updated, copy the new version here and make the same changes, or remove
this folder and the `[patch.crates-io]` entry in the main `Cargo.toml`.
