# RDM — Rusty Download Manager

A native Windows 10/11 download manager written in Rust. RDM uses GPUI, not a webview, Electron, or Tauri. The interface is dark-first, with translucent Hyperglass panels, native Mica on Windows 11, an acrylic fallback on Windows 10, and an optional light theme.

## Download the Windows executable

You do not need Rust installed. Open **Actions → Windows build → latest successful run** and download **rdm-windows-x64** (`rdm.exe`) or **rdm-portable-windows-x64** (`rdm-windows-x64.zip`). Tagged `v*` releases also attach the executable, portable ZIP, and browser extension ZIP. The workflow builds on `windows-latest` with Rust 1.100.0 and the `x86_64-pc-windows-msvc` target.

Run `rdm.exe`. It is portable: state is stored in `%LOCALAPPDATA%\RDM` and downloads default to your Windows Downloads folder. Windows SmartScreen may warn because the executable is not code-signed; verify the source and workflow before running it.

## Features

- Native GPUI interface, virtualized download list, live progress/speed/ETA/size, search, and status filters.
- Tokio + reqwest with rustls; HEAD and range probes, redirects, cookies, custom headers, and single-connection fallback.
- 16 connections by default, configurable from 1–64 per file and globally; dynamic segment splitting/work stealing.
- Preallocated `.part` files, direct positioned writes, atomic final rename, persistent queue and segment state, pause/resume, crash recovery, retries with backoff, and optional SHA-256/MD5 verification.
- Global/per-file speed limits and concurrent queue scheduling.
- Clipboard URL detection and native URL drag/drop.
- Commands tab with live stdout/stderr, cancel, history, administrator option, and support for Winget, npm, Cargo, pip, curl, wget, and PowerShell `Invoke-WebRequest`.
- Winget acceleration: resolve an installer through `winget show` or a local `--manifest` YAML file/directory, download it through RDM, verify a supplied SHA-256, and run a known silent EXE/MSI installer; failures automatically fall back to plain Winget. Packages without a safe direct installer use plain Winget.
- Generic GET URL acceleration is opt-in. Safe curl/wget/Invoke-WebRequest commands are downloaded through RDM and the resulting path is printed; commands with methods, bodies, pipelines, or other unsafe options run unchanged.
- Tray/minimize, optional Windows startup, localhost HTTP bridge, Chrome/Edge extension, and a CLI that reuses the same engine and runner.

## Quick start

1. Download `rdm.exe` from Actions or Releases and run it.
2. Paste an HTTP(S) URL in **Add URL** and click **Add download**, or drag a link from your browser.
3. Use the sidebar to filter downloads and the row controls to pause, resume, open the folder, or remove a record.
4. Open **Settings** to change folder, connections, limits, proxy, theme, startup, and bridge options.
5. For browser integration, load `browser-extension/` as an unpacked extension in Chrome or Edge. Copy the bridge token from RDM Settings and paste it into the extension options.

See [SETUP.md](SETUP.md) for a short setup guide and troubleshooting.

## CLI

```powershell
rdm get https://example.com/file.zip
rdm get https://example.com/file.zip --output .\file.zip --connections 32 --limit 1048576
rdm get https://example.com/file.zip --header "Referer: https://example.com" --checksum sha256:<hex>
rdm run winget install --id Microsoft.PowerToys
rdm run --admin winget install --id Git.Git
rdm run --accelerate-urls curl -L https://example.com/file.zip -o file.zip
rdm --background
```

If the GUI is running, CLI requests are sent to its authenticated localhost bridge; otherwise the CLI starts the same engine/runner directly. The bridge listens only on `127.0.0.1:17891` by default and requires `X-RDM-Token` (or `Authorization: Bearer <token>`). The token is stored in `%LOCALAPPDATA%\RDM\bridge-token` and can be copied from Settings. The `/health` endpoint is public; all state-changing and state-reading endpoints are authenticated.

## Build and repository layout

The repository is a Cargo workspace with `crates/engine`, `crates/runner`, and `crates/app`. The app is native GPUI; no webview dependency is used. The pinned Windows-capable GPUI revision is **`53f1ec86814bedabd8a926401a0db8a3b95e85cd`** from [`gelenmedya/rf-gpui`](https://github.com/gelenmedya/rf-gpui), matching Rusty Files. The Windows accessibility patch is pinned to the same revision.

```powershell
cargo test --workspace
cargo build --release -p rdm --target x86_64-pc-windows-msvc
```

Release settings: `opt-level=3`, `lto=true`, `codegen-units=1`, `strip=true`, `panic="abort"`. The Windows workflow builds and uploads `rdm.exe`; a local build is optional. The idle RAM target is under 60 MB, but it is hardware/driver dependent and is not asserted in CI.

## Security and limitations

- The bridge is loopback-only and token-authenticated; do not expose it through a proxy or tunnel.
- Winget direct execution is limited to known EXE/MSI installer types with safe silent switches. Unknown/portable/ZIP packages fall back to plain Winget.
- A server that ignores ranges is downloaded with one connection. Resume is attempted with a Range request; if the server ignores it, RDM restarts that file safely.
- Mica is used on Windows 11 build 22621+; Windows 10 uses the native blurred/acrylic fallback when supported by the compositor.
- RDM is not affiliated with Rusty Files or Microsoft.

## License

MIT. See [LICENSE](LICENSE).
