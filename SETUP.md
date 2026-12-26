# RDM setup

## 1. Get the executable

Open the repository’s **Actions** tab, select **Windows build**, then open the latest successful run and download **rdm-windows-x64** (`rdm.exe`). On a tagged `v*` release, download `rdm.exe` directly from Releases. No local Rust installation is required.

## 2. Run RDM

Double-click `rdm.exe`. The default folder is your Windows Downloads folder. State, settings, and command history are stored under `%LOCALAPPDATA%\RDM`. To start hidden in the tray, run `rdm.exe --background`.

## 3. Install the Chrome/Edge extension

1. Open `chrome://extensions` (Chrome) or `edge://extensions` (Edge).
2. Enable **Developer mode** and choose **Load unpacked**.
3. Select the repository’s `browser-extension` folder, or extract `rdm-browser-extension.zip` and select that folder.
4. In RDM, open **Settings → Copy bridge token**.
5. Open the extension’s **Connection settings**, paste the token, and save. Keep port `17891` unless you changed it in RDM.
6. Right-click a link and choose **Send link to RDM**, or use the extension popup. Automatic interception is optional and off by default.

## 4. Commands and Winget

Use the **Commands** tab or `rdm run <command>`. Winget acceleration is enabled by default; it resolves `winget show` or local `--manifest` YAML, downloads supported EXE/MSI installers through RDM, and falls back to plain Winget if resolution, download, checksum, or direct execution fails. Enable **Run as administrator** for commands that require elevation. For curl/wget/Invoke-WebRequest, enable **Accelerate generic URLs** to download safe GET URLs through RDM instead of running the original network request.

## Troubleshooting

- **Bridge offline:** start RDM, check that port `17891` is free, and restart RDM after changing the port.
- **Token rejected:** copy the current token from RDM Settings again; the token is generated per user data directory.
- **Downloads fail:** check proxy settings, URL access, and the error shown in the row; use Resume to retry.
- **Range fallback:** servers that ignore ranges are downloaded with one connection. Resume is retried with a Range request; if ignored, the file restarts safely.
- **Mica unavailable:** Windows 10 uses acrylic/blur when the compositor supports it; Windows 11 uses Mica on build 22621+.
- **SmartScreen warning:** the release executable is unsigned. Verify the repository and Actions workflow before running it.
