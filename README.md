# Antigravity Usage HUD (`agy-usage-hud`)

Ultra-lightweight Rust floating HUD + macOS menu bar widget for monitoring **Google Antigravity CLI** (`agy`) quotas on Intel macOS Sequoia (`x86_64-apple-darwin`).

## Features
- **Menu bar icon + floating HUD card** (`LSUIElement = true`, no Dock clutter).
- **All Antigravity model groups**: displays **Gemini Models** and **Claude & GPT** 5-hour (`5h`) and weekly (`7d`) limits with live reset countdowns (`↻ 2h 14m`).
- **Low resource footprint**: pure Rust (`eframe`/`egui` + `glow` + `tray-icon`), no Electron/Chromium, polls `agy usage --json` on a background thread once per minute (configurable: `30s` / `1m` / `2m` / `5m`), ~0% idle CPU.
- **Zero token burn**: reads directly from the official `agy usage --json` command (falls back to `agy -p "/usage" --output-format json` for older CLI versions).
- **Toggle Remaining / Used**, drag anywhere on the header to reposition, hide to menu bar with `—`.

## Download & Run on Intel MacBook Pro (macOS Sequoia)
1. Go to the **Releases** page (or latest **Actions** artifact) and download `AgyUsageHUD-macos-x86_64.zip`.
2. Unzip it and drag `AgyUsageHUD.app` into `/Applications`.
3. Because the app is ad-hoc signed (not notarized with a paid Apple Developer ID), run this once in Terminal to clear the quarantine flag on Sequoia:
   ```sh
   xattr -dr com.apple.quarantine /Applications/AgyUsageHUD.app
   ```
4. Launch `AgyUsageHUD.app`. Make sure the Antigravity CLI (`agy`) is installed and signed in with your Antigravity account (not a raw Gemini API key).

### Optional: Preview with sample data
```sh
/Applications/AgyUsageHUD.app/Contents/MacOS/agy-usage-hud --demo
```

## Build Locally
```sh
cargo test
cargo build --release
```
