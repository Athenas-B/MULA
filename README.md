# MULA - Managed Utility Local Automator

A cross-platform companion app built with Tauri (Rust + Web frontend) that manages background services and utilities.

## Features

- **VSD Server** — HLS stream downloader (M3U8 + TS segments → MP4 via ffmpeg) with a Chrome/Firefox extension
- **Drive Test** — Drive inventory, SMART data and self-tests via smartmontools, plus a guarded full format
- **Wall Changer** — Automated multi-monitor wallpaper rotation from local folders and Wallhaven searches
- **System Tray** — Closing the window keeps MULA running in the tray; use the tray's *Exit* to quit

## Platforms

- Windows 11
- Pop!_OS (Linux)

## Tech Stack

- **Backend:** Rust (Tauri v2)
- **Frontend:** HTML/CSS/JavaScript
- **Modules:** Python (VSD server)
- **Build:** Cargo + npm

## Setup

### Prerequisites

- [Rust](https://rustup.rs/) (1.70+)
- [Node.js](https://nodejs.org/); `npm test` needs the version in `engines` of `package.json` (the frontend tests load the ES modules through `node:vm`)
- [Python](https://python.org/) (3.10+)
- [ffmpeg](https://ffmpeg.org/) (on PATH or set as `VSD_FFMPEG` in `vsd.env`)
- Platform-specific:
  - **Linux:** `sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev`
  - **Windows:** WebView2 (pre-installed on Windows 11), Visual Studio Build Tools

### Module dependencies

Nothing to install by hand: on its first start, the VSD server gets its own Python environment
in MULA's data folder (`vsd/venv`) and installs `modules/vsd/requirements.txt` into it (packages
you already installed system-wide are reused). On Linux this needs `sudo apt install
python3-venv`. A `modules/vsd/.venv` you create yourself is used instead, if there is one.

VSD settings (see `modules/vsd/.env.example`) go in `vsd/vsd.env` in MULA's data folder
(`%APPDATA%\mula` on Windows, `~/.config/mula` on Linux); a `.env` next to `server.py` also works.

### Run in development

```bash
npm run tauri dev
```

### Build for production

```bash
npm run tauri build
```

This builds unsigned installers in `src-tauri/target/release/bundle/` (the NSIS `setup.exe` on
Windows, `.deb` and `.AppImage` on Linux). Installed copies can't update themselves from these;
use a release for that.

## Releasing

Installed copies of MULA check GitHub Releases for a newer version shortly after they start
and then every 12 hours. When one is found, the tray menu shows "Install update X" and the
System tab shows an "Install and restart" button. Nothing is installed until you pick one of
those. Settings in `%APPDATA%\mula` (`~/.config/mula` on Linux) are kept.

To release a version:

1. Set the new version in `src-tauri/Cargo.toml` (e.g. `2.1.0`), then commit and push.
2. Tag the commit and push the tag:
   ```bash
   git tag v2.1.0
   git push origin v2.1.0
   ```
3. `.github/workflows/release.yml` builds and signs the Windows and Linux installers, uploads
   them with `latest.json`, and publishes the release. The tag must match the version, or the
   workflow stops.

The updates are signed. The public key is `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`;
the private key and its password are the repository secrets `TAURI_SIGNING_PRIVATE_KEY` and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Keep a backup of the private key (`~/.tauri/mula.key`) and
its password: without them, no installed copy will accept another update, and everyone has to
reinstall by hand from a release signed with a new key.

## Project Structure

```
MULA/
├── src/                  # Frontend (HTML/CSS/JS)
├── src-tauri/            # Rust backend (Tauri)
│   ├── src/
│   │   ├── main.rs       # Entry point
│   │   ├── lib.rs        # App setup, tray, VSD + Drive Test commands
│   │   ├── elevated_helper.rs  # Admin-rights execution (smartctl helper, one-shot scripts)
│   │   ├── startup.rs    # Start with Windows
│   │   └── wallchanger/  # Wall Changer (settings, service, queues, Wallhaven, rendering)
│   ├── Cargo.toml
│   └── tauri.conf.json
├── modules/              # Python service modules
│   └── vsd/
│       ├── server.py     # VSD companion server (Flask)
│       ├── requirements.txt
│       └── .env.example  # Configuration template
└── package.json
```

## VSD Module

The VSD server downloads HLS streams by:
1. Fetching the M3U8 playlist
2. Downloading all .ts segments (with retry)
3. Remuxing into MP4 with ffmpeg (preserving metadata)

### API

| Endpoint | Method | Description |
|----------|--------|-------------|
| `/health` | GET | Server status |
| `/download` | POST | Start a download job |
| `/progress/<id>` | GET | Check job progress |
| `/logs` | GET | Tail server logs |
| `/open` | POST | Open a downloaded file with the default app |
| `/config/download_dir` | GET/POST | Read / change the download folder (POST only from MULA) |

The server only accepts requests from the VSD browser extension (`chrome-extension://` /
`moz-extension://` origins) or from local callers that send no `Origin` header (MULA itself).
Requests from web pages and DNS-rebinding hosts are rejected, `/open` only opens files VSD
downloaded, and only `http(s)` URLs are fetched.

## Drive Test notes

- SMART access needs administrator rights. MULA starts one elevated helper per session (one UAC
  prompt) that only runs `smartctl` — installed outside the user profile — with a fixed allowlist
  of read-only / self-test commands. It exits on its own when MULA exits.
- Formatting always asks for administrator rights separately and refuses the disk Windows runs from.

## License

MIT
