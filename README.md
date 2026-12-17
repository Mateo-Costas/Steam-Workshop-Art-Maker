# WorkshopArt

<div align="center">

![Rust](https://img.shields.io/badge/Rust-Tauri%202-B7410E?logo=rust&logoColor=white)
![Python](https://img.shields.io/badge/Python-3.11%2B-blue?logo=python&logoColor=white)
![Platform](https://img.shields.io/badge/Platform-Windows-lightgrey?logo=windows)
![AI](https://img.shields.io/badge/AI-Real--ESRGAN%20%7C%20Real--CUGAN%20%7C%20RIFE-orange)
![Version](https://img.shields.io/badge/Version-3.0-blue)
![Lang](https://img.shields.io/badge/Lang-ES%20%7C%20EN%20%7C%20PT--BR-green)
[![Tests](https://github.com/Mateo-Costas/Steam-Workshop-Art-Maker/actions/workflows/tests.yml/badge.svg)](https://github.com/Mateo-Costas/Steam-Workshop-Art-Maker/actions/workflows/tests.yml)

**Animated GIF artwork for every Steam profile showcase.**

Turn videos, GIFs and images into upload-ready pieces for the Artwork, Screenshot and Workshop showcases: every piece stays under Steam's 5 MB limit, all the pieces of a layout play in sync, and the trailer-byte patch is applied so Steam shows them at full size.

[⬇ Download the installer](../../releases/latest) · [Itch.io](https://mxteoo7.itch.io/workshopart-pro) · [⭐ Patreon](https://www.patreon.com/mxteoo7) · [Report a bug](../../issues/new)

</div>

---

The full app is free for personal use. The source is public so you can read and verify it, but it is **not** open source: see [LICENSE](LICENSE).

---

## What's new in v3.0

A new desktop app: the same operations in a much lighter program.

- **Rebuilt in Rust and Tauri**: the presets, encoders, quality search, file names and Steam steps are the same as in v2.2, but the app is ready in under a second (about 11 s before), uses about 150 MB of RAM (about 540 MB before) and the installer is under 3 MB (the old .exe was 166 MB).
- **A real installer**: it installs for your Windows user only, so it needs no administrator rights, and uninstalling can also delete the downloaded tools and settings.
- **Steam login in its own window**: the Upload Tool opens a Steam window where you log in yourself. WorkshopArt no longer reads Firefox cookies or a `steam_cookies.json` file, and your password never passes through its code.
- **Cancel leaves nothing behind**: cancelling a video → GIF conversion deletes the half-written GIF, and the downloads of tools and AI models can be cancelled too.
- **Everything in v2.2 is included**: verified downloads, safer inputs, faster fragmenting, color styles, saved sliders and the new-version notice (see below).

The Python version (`main.py`, `src/`) stays in the repository and still runs from source.

---

## What's new in v2.2

A security and speed release.

- **Security fixes**: Pillow 13 (more than 40 CVEs fixed in the image decoders), requests 2.33, opencv-python 4.8.1.78 and pytest 9.0.3. Python 3.11 or newer is now required (Pillow 13 dropped 3.10, which is end-of-life).
- **Verified downloads**: every tool the app downloads and runs (FFmpeg, gifski, gifsicle, Real-ESRGAN, Real-CUGAN, RIFE) is checked against its SHA-256 before it is used, and archives are extracted by file name only.
- **Safer inputs**: images are opened only with the decoders the app needs (GIF, PNG, JPEG, BMP, WEBP), so a disguised TIFF/PDF/EPS file is refused; damaged GIFs no longer crash the app; the profile check only contacts steamcommunity.com; the Upload Tool only reads and sends cookies of steamcommunity.com / steampowered.com.
- **Faster fragmenting**: the source is decoded once for all the pieces instead of once per piece, and the quality search tries the best quality first and then searches with the heaviest piece only. gifski runs up to 7 times less often (a set that fits at full quality takes one pass instead of seven; one that needs a lower frame rate, about half the runs).
- **Faster color adjustments**: GIF frames are adjusted in parallel (about 2x on a 4-core CPU).
- **Cancel really cancels**: the Cancel button now stops FFmpeg, gifski, Real-ESRGAN, Real-CUGAN and RIFE at once, and never leaves half a set of fragments behind.
- **Color styles**: Original, Soft, Vivid, Intense, Warm and Cool set the five sliders in one click, and the sliders keep their values between sessions.
- **Lighter first launch**: RIFE (~410 MB) is downloaded the first time you use *Smooth animation* instead of on first launch.
- **New-version notice**: a button in the header tells you when a new release is out (one anonymous request to GitHub per day; turn it off in Help).

---

## What's new in v2.1

A quality release: no new features, everything that was there now works as intended.

- **Correct playback speed**: GIFs above 20 fps (and RIFE results) no longer play slowed down, and variable frame delays are preserved.
- **No distortion**: videos and GIFs that are not 16:9 are cropped to the showcase instead of stretched.
- **Pieces always in sync**: every preset encodes all its pieces with one shared frame rate and quality, including the FFmpeg fallback and the ≤ 5 MB optimizer (which used to wreck the timing).
- **AI fixes**: the 2x/3x models no longer produce scrambled images, the right model is used when `realesrgan-ncnn-py` is installed, and Real-CUGAN is downloaded and detected correctly.
- **RIFE works** again ("Smooth animation" always failed on Windows).
- **Step 4** copies the console snippet that matches your format (artwork, screenshot, workshop or panorama), and the Upload Tool opens with the right preset.
- **Safer files**: converting a video never overwrites a GIF of the same name next to it.
- **First launch**: gifski downloads again (new release format), a failed AI-model download no longer stops the app from opening, and the startup screen stays responsive.
- **GPU detection** works on current Windows 11 (no `wmic`) and shows the real VRAM of cards above 4 GB.
- **Drag & drop** no longer closes the app, and works with accented or Japanese file names.
- Fully translated interface (ES/EN/PT), stacked layout for narrow windows, and Python 3.13/3.14 support.

---

## Features

- **10 showcase presets** covering every profile layout (table below), with a live preview of the cut before fragmenting.
- **AI upscaling** with Real-ESRGAN and Real-CUGAN (GPU via Vulkan, CPU fallback). Tell the app whether your content is anime and it picks the best model.
- **Frame interpolation** with RIFE (2x or 4x frames) for smoother animations.
- **Color adjustments**: contrast, saturation, vibrance, sharpness and temperature, with an animated live preview and one-click styles.
- **Video → GIF** with trim, frame rate and size options.
- **1-click pipeline**: AI + colors + fragmentation in one go.
- **≤ 5 MB optimizer** for GIFs you already have, keeping a set of pieces in sync.
- **Steam tools**: console snippet per format, automatic Upload Tool, profile check (public, level 10+) and ZIP export with instructions.
- **Interface in Spanish, English and Portuguese**, adjustable text size, drag & drop, keyboard shortcuts.
- **Zero setup**: FFmpeg, gifski, gifsicle and the AI models are downloaded (and SHA-256 verified) on first launch; RIFE the first time you use it.

---

## Showcase presets

| Preset | Pieces | Size of each piece | Upload as |
|---|---|---|---|
| Workshop Showcase · 5 parts | 5 | 127 × 354 (one 638 × 354 image cut into columns) | Workshop |
| Artwork · main + side | 2 | 506 and 100 px wide, any height | Artwork |
| Featured Artwork | 1 | 630 px wide, any height | Artwork |
| Single artwork 16:9 | 1 | 630 × 354 | Artwork |
| Artwork 4-grid | 4 | 245 × 245 | Artwork |
| Panorama | 5 | 630 × 360 | Artwork (size trick) |
| Screenshot · 1 slot | 1 | 638 × 354 | Screenshot |
| Screenshot · 4 pieces | 4 | 638 × 354 | Screenshot |
| Workshop · 5 squares | 5 | 150 × 150 | Workshop |
| Workshop · 5 squares (native) | 5 | 119 × 119 | Workshop |

The source is scaled to fill the layout and center-cropped (never stretched). Presets with "any height" keep the source aspect ratio. Animated pieces are encoded with gifski (best quality that fits) or FFmpeg as a fallback; still images become JPEG pieces.

---

## Requirements

| | |
|---|---|
| **OS** | Windows 10 / 11 (64-bit), with WebView2 (built into Windows; the installer fetches it if missing) |
| **Python** | 3.11 or newer (only to run the Python version from source) |
| **GPU** | Any Vulkan-capable GPU recommended for the AI (NVIDIA, AMD, Intel Arc). CPU works, slower. |
| **Disk** | About 1 GB for the tools and models downloaded on first launch |
| **Internet** | Needed on first launch for those downloads |

---

## Run from source

The desktop app is built with Rust and Tauri: see [desktop/README.md](desktop/README.md). The Python version runs like this:

```bash
git clone https://github.com/Mateo-Costas/Steam-Workshop-Art-Maker.git
cd Steam-Workshop-Art-Maker
python -m venv .venv
.venv\Scripts\activate
pip install -r requirements.txt
python main.py
```

On first launch the app downloads FFmpeg, gifski, gifsicle, Real-ESRGAN and Real-CUGAN into `SteamWorkshopAppData/` next to `main.py` (RIFE when you first use it). Every archive is checked against its SHA-256 before anything is extracted. Optional extras:

```bash
pip install playwright browser_cookie3   # automatic upload with the Upload Tool
pip install realesrgan-ncnn-py           # slightly faster Real-ESRGAN
```

---

## How to use

1. **File**: drop a video, GIF or image on the window (or `Ctrl+O`) and say whether it is anime.
2. **Process** (optional): AI upscaling, color adjustments, video → GIF or RIFE smoothing.
3. **Fragment**: pick the showcase preset, check the preview and click *Fragment*. Pieces are saved in `<name>_workshop/fragmentos/` next to your file.
4. **Upload**: use the Upload Tool, or upload manually as below.

Shortcuts: `Ctrl+O` open file · `Ctrl+1…4` go to a step · `F1` help.

---

## Uploading to Steam manually

1. Open `https://steamcommunity.com/sharedfiles/edititem/767/3/`.
2. Open the browser console (**F12 → Console**), paste the snippet for your format (step 4's *Copy JS* button copies the right one) and press Enter.
3. Upload the file, give it a title, tick the agreement box and save. Repeat for every piece.
4. Edit your profile and place each piece in its showcase slot. Showcases need a level 10+ account.

**Workshop**
```javascript
$J('[name=consumer_app_id]').val(480);
$J('[name=file_type]').val(0);
$J('[name=visibility]').val(0);
```

**Artwork**
```javascript
$J('[name=consumer_app_id]').val(767);
$J('[name=file_type]').val(3);
$J('[name=visibility]').val(0);
```

**Screenshot**
```javascript
$J('[name=consumer_app_id]').val(767);
$J('[name=file_type]').val(5);
$J('[name=visibility]').val(0);
```

**Panorama** (artwork with faked dimensions so Steam accepts the wide banner)
```javascript
$J('#image_width').val(1000).attr('id', '');
$J('#image_height').val(1).attr('id', '');
$J('[name=consumer_app_id]').val(767);
$J('[name=file_type]').val(3);
$J('[name=visibility]').val(0);
```

The **Upload Tool** does all of this automatically. In the desktop app you log in to Steam in the tool's own window, and WorkshopArt never sees your password. The Python version uses instead your Steam session in Firefox (read through `browser_cookie3`; current Chrome and Edge encrypt their cookies so other programs cannot read them) or a `steam_cookies.json` file next to the app. Close Firefox before uploading, and never share that file: it contains your Steam session.

---

## GIF requirements on Steam

| Property | Value |
|---|---|
| Max size | **5 MiB (5,242,880 bytes)** per file; WorkshopArt keeps 16 KiB of margin |
| Last byte | `0x21` instead of the `0x3B` trailer, so Steam shows the GIF at full size (applied automatically) |
| Loop | Infinite |
| Sync | All pieces of a layout share frame rate and duration |

---

## AI models

Downloaded automatically (also from *Download models* in step 2):

| Model | Scale | Best for |
|---|---|---|
| `realesr-animevideov3-x2 / x3 / x4` | 2x / 3x / 4x | Anime and games (fast) |
| `realesrgan-x4plus-anime` | 4x | Anime illustrations |
| `realesrgan-x4plus` | 4x | General content |
| Real-CUGAN SE (2x, 3x, 4x) | 2x–4x | Anime, with optional denoise |

Other Real-ESRGAN `.bin`/`.param` pairs copied into `SteamWorkshopAppData/models/` appear in the list too.

---

## Project structure

```
Steam-Workshop-Art-Maker/
├── main.py                 # entry point: first-run downloads + main window (--upload-tool)
├── upload_tool.py          # Upload Tool window
├── WorkshopArt.spec        # PyInstaller build
├── requirements.txt        # requirements-dev.txt adds pytest, pyflakes, PyInstaller
├── tests/                  # engine tests (pytest)
├── desktop/                # the v3 desktop app in Rust + Tauri (see desktop/README.md)
└── src/
    ├── app_paths.py        # app folders, version, tool lookup
    ├── config.py           # config.json
    ├── i18n.py             # ES / EN / PT texts
    ├── gif_utils.py        # GIF timing, Steam-patched files, allowed image formats
    ├── video_utils.py      # video probing and thumbnails (OpenCV)
    ├── downloads.py        # SHA-256 verified downloads
    ├── tools.py            # FFmpeg / gifski / RIFE installers (pinned releases + checksums)
    ├── models.py           # AI model registry and downloads
    ├── steam_profile.py    # public profile lookups (steamcommunity.com only)
    ├── updates.py          # new-version notice (GitHub Releases)
    ├── processing/         # engine: fragmentation, encoding, AI, colors, size optimizer
    ├── ui/                 # main window, the four steps, widgets, theme
    │   └── logic/          # actions behind the buttons, by domain
    ├── fragment_preview.py # preview of the cut
    ├── quality_report.py   # before/after report after AI processing
    └── steam_uploader.py   # automatic upload (Playwright)
```

---

## Tests and building the .exe

```bash
pip install -r requirements-dev.txt playwright browser_cookie3
pytest tests                      # engine tests (needs the FFmpeg the app downloads)
python tests/ui_check.py          # drives the real window through the whole workflow
pip-audit -r requirements.txt     # known vulnerabilities in the dependencies
pyinstaller WorkshopArt.spec      # -> dist/WorkshopArt.exe
```

GitHub Actions runs the lint, the tests, the UI check and pip-audit on every pull request (`.github/workflows/tests.yml`). The desktop app's checks and installer build are described in [desktop/README.md](desktop/README.md).

---

## FAQ

### How do I make an animated Steam profile showcase?

Drop a video, GIF or image on WorkshopArt, pick the layout in step 3 and click *Fragment*. Then upload every piece with the Upload Tool (or [by hand](#uploading-to-steam-manually)) and place each one in its slot when you edit your Steam profile. Showcases need a Steam account of level 10 or higher.

### Why does Steam show my animated artwork small instead of at full width?

Steam only renders a GIF at full width when its last byte is `0x21` instead of the usual GIF trailer `0x3B`. WorkshopArt applies that patch to every piece it makes.

### How do I get an animated GIF under Steam's 5 MB limit?

Steam rejects files over 5 MiB (5,242,880 bytes). WorkshopArt encodes every piece at the best quality that still fits, with 16 KiB of margin. For GIFs you already have, *Optimize ≤ 5 MB* in step 3 shrinks them and keeps a set of pieces in sync. If a layout still does not fit, trim the clip: long or very detailed animations cannot fit.

### Why do the pieces of my showcase play out of sync?

The pieces of a layout only stay aligned when they all have the same frame rate and duration. WorkshopArt cuts every piece from the same source and encodes them all with one shared frame rate and quality.

### What size does each Steam showcase piece need?

It depends on the layout: 506 and 100 px wide for the artwork main + side, 630 px wide for a featured artwork, five 127 × 354 columns for the Workshop showcase. The [Showcase presets](#showcase-presets) table lists all ten.

### How do I upload a GIF as a Steam artwork, screenshot or Workshop item?

Steam's upload page needs a few form values changed in the browser console first. Step 4's *Copy JS* button copies the right snippet for your format ([details](#uploading-to-steam-manually)), and the Upload Tool does the whole upload for you.

### Is WorkshopArt free?

Yes, for personal, non-commercial use. See [LICENSE](LICENSE).

---

## Troubleshooting

| Problem | Solution |
|---|---|
| Windows SmartScreen blocks the installer or the .exe | *More info → Run anyway*. They are not code-signed; the full source is here to verify them. |
| First launch takes a while | The tools and models are being downloaded; progress is shown on the startup screen. |
| "El SHA-256 no coincide" | The download was damaged or altered and was deleted. Check your connection (or proxy/antivirus) and try again. |
| GPU not detected | Update the graphics drivers (Vulkan support is required). |
| The AI fails on the GPU | Turn off *Use GPU* in step 2 and try again. |
| A preset does not fit in 5 MB | Trim the clip; long or very detailed animations cannot fit. |
| Steam rejects the upload | Paste the console snippet before saving and check the file is under 5 MB. |
| Anything else | Details in `SteamWorkshopAppData/logs/runtime.log`. |

---

## Credits

- [Real-ESRGAN](https://github.com/xinntao/Real-ESRGAN) by Xintao Wang et al.
- [Real-CUGAN](https://github.com/bilibili/ailab/tree/main/Real-CUGAN) by Bilibili, [ncnn port](https://github.com/nihui/realcugan-ncnn-vulkan) by nihui
- [RIFE ncnn Vulkan](https://github.com/nihui/rife-ncnn-vulkan) by nihui
- [gifski](https://github.com/ImageOptim/gifski) by Kornel Lesiński
- [gifsicle](https://github.com/kohler/gifsicle) by Eddie Kohler
- [FFmpeg](https://ffmpeg.org/), [OpenCV](https://opencv.org/), [Pillow](https://python-pillow.org/)
- [Tauri](https://tauri.app/) (desktop app), [CustomTkinter](https://github.com/TomSchimansky/CustomTkinter) by Tom Schimansky (Python version)

---

## License

Proprietary software, free for personal, non-commercial use. Redistribution, modification and commercial use are not permitted without written permission from the author. See [LICENSE](LICENSE).
