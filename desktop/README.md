# WorkshopArt desktop (Rust + Tauri)

The Rust/Tauri build of WorkshopArt. It does the same operations as the Python
v2.1 app (same presets, encoders, quality search, file names, manifests, logs
and Steam upload steps) in a smaller, faster program.

```
desktop/
├── Cargo.toml          # workspace: engine + app
├── engine/             # wkart-engine: all processing, no UI (library)
│   ├── src/            # split, encode, shrink, color, quality, models, rife, steam...
│   └── tests/          # parity tests against images produced by the Python code
├── app/                # wkart-app: the Tauri shell (windows, jobs, uploader)
│   ├── src/
│   ├── capabilities/   # what the web pages may call
│   └── tauri.conf.json # bundle: NSIS installer, per-user
├── web/                # the interface: plain HTML, CSS and JavaScript, no build step
│   └── i18n.json       # ES / EN / PT texts (exported from src/i18n.py)
├── tests/              # node --test: number formatting against Python's str.format
└── tools/              # dump scripts, icon, smoke check, Steam mock
```

The heavy work is done by the same external programs as before (FFmpeg,
gifski, gifsicle, Real-ESRGAN, Real-CUGAN, RIFE). They are downloaded on first
run or when first needed into `SteamWorkshopAppData/` next to the executable
and run as separate processes; none of them is linked into or shipped with WorkshopArt.exe.

## Requirements

- Rust 1.92 or newer (`rustup`), with the MSVC toolchain.
- Tauri CLI 2: `cargo install tauri-cli --version "^2" --locked`.
- Node.js 22 or newer, only for the web tests and the smoke check.
- WebView2 (ships with Windows 10/11; the installer fetches it if missing).

## Build and run

```bash
cd desktop
cargo build -p wkart-app             # debug build: target/debug/WorkshopArt.exe
cargo tauri build                    # release + installer: target/release/bundle/nsis/
```

The installer is per-user and needs no administrator rights. Uninstalling keeps
`config.json` and the downloaded tools unless *Delete the application data* is
ticked (`uninstall.exe /S /DELETEAPPDATA` when silent); `app/windows/hooks.nsh`
does that part.

The web pages are embedded at compile time: after editing `web/`, build again.
`WorkshopArt.exe --upload-tool [--fragments FILE ...] [--preset KEY]` opens only
the Upload Tool, as in the Python build.

## Tests

```bash
cd desktop
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
node --test tests/*.test.mjs
```

The parity tests compare the colour tools and the quality metrics with images
and numbers produced by the Python code (`engine/tests/golden/make_*.py`
regenerates them from the Python sources).

## Development hooks

| Variable | Builds | Effect |
|---|---|---|
| `WKART_HOME` | all | Use this folder instead of the executable's folder for `config.json` and `SteamWorkshopAppData/`. |
| `WKART_DEVTOOLS_PORT` | debug | Open the web views to the Chrome DevTools protocol on this port. |
| `WKART_STEAM_BASE` | debug | Point the uploader at another Steam Community address (the mock below). |

### Smoke check of the interface

With a debug build running on a scratch home:

```bash
WKART_HOME=/path/to/scratch WKART_DEVTOOLS_PORT=9333 target/debug/WorkshopArt.exe
node tools/smoke.mjs
```

It visits the four steps, the help and the fragment-result dialog in every
language and fails on text only a bug produces (`null`, `undefined`, `NaN`,
`[object Object]`, an unfilled `{placeholder}`, a bare translation key) or on a
script error.

### Uploader end to end, without Steam

```bash
python tools/mock_steam.py mock-out
WKART_STEAM_BASE=http://127.0.0.1:8765 WKART_DEVTOOLS_PORT=9333 target/debug/WorkshopArt.exe
```

In the Upload Tool, *Iniciar sesión en Steam* logs in to the mock at once and
every upload is recorded in `mock-out/records.jsonl`: the form fields as the
uploader left them and each file's name, type, size, SHA-256 and last byte.
Never test the uploader against the real Steam: it publishes on the account.

## Differences from the Python build

- Steam login happens inside the app's own Steam window; no browser cookies or
  `steam_cookies.json` are read, and no credential passes through the code.
- Previews are lossless WebP; video previews show 60 frames.
- Downloads of models and tools can be cancelled.

## Third-party programs

Downloaded when needed and run as separate executables under their own licences:
FFmpeg (GPL build from BtbN/FFmpeg-Builds), gifski (AGPL-3.0), gifsicle
(GPL-2.0), Real-ESRGAN ncnn Vulkan (MIT), Real-CUGAN ncnn Vulkan (MIT), RIFE
ncnn Vulkan (MIT). Rust crates are listed in `Cargo.lock`.
