# Building

Requirements: Windows 10 or 11 and Rust 1.95 or newer, with either the MSVC
toolchain (Visual Studio Build Tools) or `x86_64-pc-windows-gnullvm` with
llvm-mingw.

```powershell
cargo test --workspace
cargo run -p tokenpulse              # debug build with a console
cargo build --release -p tokenpulse  # target/release/tokenpulse.exe
```

`--page models` or `--page settings/3` opens the dashboard at that page.

To try a build without touching your own data, point it at another folder. Only
one copy of the app runs at a time, so close the installed one first:

```powershell
$env:AIM_DATA_DIR = "C:\Temp\aim-test"
cargo run -p tokenpulse
```

## Core and CLI

The CLI runs collectors, migrations and queries without the interface, also on
other systems:

```bash
cargo test -p aim-core
cargo run -p aim-cli -- collect
cargo run -p aim-cli -- status
cargo run -p aim-cli -- doctor
```

On other systems the HTTP client is a stub: providers that need the network
report that they are not available.

## Installer

`crates/aim-app/installer.nsi` needs [NSIS](https://nsis.sourceforge.io). It
installs for the current user, and adds shortcuts and an entry in the list of
installed apps.

```bash
./scripts/build-release.sh   # tests, build and installer
```

GitHub Actions (`.github/workflows/build.yml`) does the same for every pull
request and offers the exe and the installer as artifacts. It also starts every
page with sample data and keeps a picture of each, in light and dark, and it upgrades
the released version with the new installer and uninstalls it. A library with
a license that is not in `about.toml` stops the build.

## Releasing

Push a tag with the version, such as `v1.3.0`. GitHub Actions then tests and
builds that version, attests the installer and puts it in a draft release, ready
to be published. This checks where a downloaded installer was built:

```bash
gh attestation verify TokenPulse_1.3.0_x64-setup.exe -R prajwalpatil2204/TokenPulse
```

## Icons

`python scripts/generate-icons.py` draws all icons in `crates/aim-app/icons`
again. It needs only the standard library.

## Version

The version is set once, in the `[workspace.package]` section of `Cargo.toml`.
