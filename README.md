# Meteor Blitz - a modern port

A love letter to Alley Labs' *Meteor Blitz* (iOS, 2009), preserved and remade in Rust for modern hardware. The game logic, tuning, waves, weapons, and bosses faithfully recreate the original 1.4 release, built from its original art, music, and sound. On top of that faithful core, the presentation is rebuilt for today's machines: widescreen and ultrawide support, up to 4K resolution, high refresh rates up to 240 Hz / uncapped, 8x Real-ESRGAN art, per-pixel PBR sprite lighting, 5-mip ACES bloom, real-time GPU Gas Physics, and rebindable controls. One Rust + macroquad codebase runs on macOS, Windows, Linux (including the Steam Deck), and the web (WASM) with keyboard, mouse, gamepad, and mobile touch controls.

**Play it in your browser: https://meteor-blitz.c21r.com/** or read the **[Interactive Graphics Overhaul Review](https://meteor-blitz.c21r.com/review.html)**.

![Gameplay](screenshots/gameplay.png)

| | |
|---|---|
| ![Laser fight in world 6](screenshots/gameplay-laser.png) | ![The lava world](screenshots/gameplay-lava.png) |
| ![Rocks and enemies on the crater world](screenshots/gameplay-craters.png) | ![High scores](screenshots/scores.png) |
| ![Options](screenshots/options.png) | ![Rebindable controls](screenshots/controls.png) |

All screenshots are taken at the original's 480x320 with lighting and effects on; the window can be any size up to 4K, from 3:2 to 21:9.

### Original and port

The original 1.4 release in an iPhone emulator, next to the same screen in the port.

| Original (iPhone, 2009) | This port |
|---|---|
| ![Original main menu](screenshots/original/menu.png) | ![Port main menu](screenshots/menu.png) |
| ![Original World 1 Stage 1](screenshots/original/gameplay.png) | ![Port World 1 Stage 1](screenshots/gameplay-stage1.png) |
| ![Original pause menu](screenshots/original/pause.png) | ![Port pause menu](screenshots/pause.png) |

## What's new

- **Widescreen and ultrawide.** The view follows the window from 3:2 up to 21:9. You see more of the playfield at the original scale; the HUD pins to the screen edges and menus stay centred. The window resizes freely, and F11 or Alt+Enter toggles fullscreen.
- **Resolution up to 4K.** Options > Resolution sets the window and render target to 854x480, 1280x720, 1920x1080, 2560x1440 or 3840x2160; Window follows the current window's fitted size.
- **120 and 144 Hz.** The simulation still runs at the original's 60 Hz, and frames in between are interpolated, so motion stays smooth at 120 or 144 fps (Options > Frame rate cap).
- **Lighting and VFX.** Dynamic point lights from explosions, shots, and the ship illuminate planet terrain (via generated normal maps) and nearby rocks and enemies with per-pixel 3D dome + bump normals, specular highlights, and Fresnel rim lighting.
- **5-mip ACES bloom, shockwaves, and GPU Gas Physics.** A progressive 5-level bloom pyramid glows from light emitters (flames, lasers, sparks, explosions, shields, tractor beams), paired with shockwaves, per-world color grading, and a real-time 2D Navier-Stokes GPU fluid simulation (`Gas Physics` particle mode, selectable alongside `Physics` and `Classic`).
- **HD art.** 8x sprites, UI, font, and 4096x4096 seamless mipmapped terrain rebuilt from the originals (`tools/upscale4x.py`, `tools/upscale8x.py`). `MB_HD=1` loads the lighter 4x set (2x terrain), `MB_HD=0` loads the original art.
- **Options screen** (the SETTINGS button): fullscreen, resolution up to 4K, widescreen, bloom, lighting and effects, frame-rate cap, audio, screen shake, and the tutorial.
- **Rebindable controls** (Options > Controls): every action has a keyboard/mouse binding and a controller binding, saved to `controls.txt`.
- **Tutorial.** The original's 27-step tutorial is ported: HELP on the main menu plays it, and "Tutorial before first game" in Options runs it before your first game.
- **Quality of life.** Settings and local high scores persist, and a run that makes the table asks for a name. Ring pickups no longer stack into one very loud sound.

Lighting and effects, bloom and widescreen can each be switched off in Options for a look closer to the original.

## The game

Everything from the original is in:

- 30 arcade stages (6 worlds × 5) and survival mode, with the original wave tables, stage clears, unlock progression and boss.
- Every enemy kind from the binary: rocks, depots, mines, shy guys, snakes, arrows, towers, seekers, lobbers and the boss.
- Cannon, fire and laser weapons, the gravity gun, bombs, boost, rings, the multiplier, power-ups and the upgrade shop.
- The pause, controls, upgrade, clear and game-over popups, ported from the original `PausePopup`.

The Global high-score tab reports that the leaderboard is offline, because the original Game Center server is gone.

## Build

```bash
cargo run --release
```

The HD art sets are committed under `assets/8x/` (the desktop default) and `assets/4x/`; `cargo run` picks them up. To regenerate them (needs `ffmpeg` and the Real-ESRGAN ncnn binary, `realesrgan-ncnn-vulkan`, passed with `--esrgan`), and the terrain normal maps:

```bash
python3 tools/upscale4x.py --only all
python3 tools/normalmaps.py
python3 tools/upscale8x.py --only all   # from the 4x set and the originals
bash tools/optimize-png.sh   # lossless recompression, last (needs oxipng)
```

Release packages (self-contained: the game data travels with the executable; saves go to `~/Library/Application Support/Meteor Blitz`, `%APPDATA%\Meteor Blitz` or `~/.local/share/meteor-blitz`):

```bash
bash tools/package-macos.sh
```

That builds a universal (Apple Silicon + Intel) `dist/Meteor Blitz.app` and `dist/MeteorBlitz-<version>-macos.dmg`. `tools/make-app.sh` builds the same app for this Mac only (GameController routes controller input to app bundles). On Windows, `tools\package-windows.ps1` builds `dist\MeteorBlitz-<version>-windows.zip`. `tools/package-linux.sh` builds `dist/MeteorBlitz-<version>-linux-x86_64.tar.gz` in a Debian 11 container (needs Docker), for distributions with glibc 2.30 or later and SteamOS.

The web build runs live at https://meteor-blitz.c21r.com/ (deployed with `tools/deploy-c21r.sh` via Cloudflare Workers Static Assets) and supports keyboard/mouse, Gamepad API controllers, and mobile touch controls.

Web build:

```bash
bash tools/build-web.sh
python3 -m http.server 8765
# then open http://localhost:8765/ (index.html)
```

To check that the wasm bundle actually renders, without a browser window (needs Node 22+ and Chrome):

```bash
node tools/web_screenshot.mjs http://127.0.0.1:8765/ /tmp/web.png 20000 1280 720
# MOCK_PAD=1 adds a fake controller that plays through the menus into stage 1.1:
MOCK_PAD=1 node tools/web_screenshot.mjs http://127.0.0.1:8765/ /tmp/pad.png 32000 1280 720
```

Windows: build with the MSVC toolchain; the controller backend uses XInput (see `AGENTS.md` for the Windows build notes).

## Controls

Defaults; everything except the sticks, Esc and menu navigation can be rebound on the Controls page.

| Action | Keyboard / mouse | Controller |
| --- | --- | --- |
| Move | WASD | left stick |
| Aim / fire | mouse + left button | right stick, or RT |
| Boost | Space | A or LB |
| Bomb | right mouse button, or B | B or RB |
| Switch weapon | Q or mouse wheel | X or Y |
| Gravity gun | E, or double-click while firing | LT |
| Pause (quit, on the main menu) | Esc | Start or View |
| Fullscreen | F11 or Alt+Enter | |
| Menus | arrows/WASD, Enter, Esc | D-pad or left stick, A, B |

Settings, bindings and local scores live in `settings.txt`, `controls.txt` and `scores.txt` next to the executable.

## Fidelity

The original look is still there underneath. `MB_WIDE=0 MB_HD=0 MB_RENDER_SCALE=1 MB_BLOOM=0 MB_FX_OFF=1` renders the original 480×320 framebuffer with the original art. Against touchHLE emulator frames, the main-menu buttons are pixel-exact, and the pause panel matches the decompiled drawing. `cargo test` covers the boss patterns, gravity gun, ground scroll, frame interpolation, the camera at wide aspects, settings, bindings, scores, the tutorial and menu navigation.

## Provenance

- `original/Meteor_Blitz_1.4_ios_2.1.ipa` - the archived iOS 1.4 release (iOS 2.1 minimum).
- `original/app/` - the extracted `.app` bundle, untouched.
- `original/textures/`, `original/audio/` - decoded PVRTC textures and WAV audio. The game plays cleaned copies of the audio (`assets/audio/`, `tools/clean_audio.py`: clipping repaired, resampled from 44,200 Hz, click-free ends and seamless music loop).
- `original/screenshots/emu/` - emulator reference frames used for rendering comparisons.

`original/` is read-only source material; derived assets live in `assets/` and are regenerated by scripts in `tools/`.

## Layout

- `src/` - the port: game screen, enemies, weapons, HUD, menus, pause popups, options and bindings, scores, controller/touch input, PBR/bloom/fluid rendering.
- `assets/` - decoded UI, terrain, sprites and audio used at runtime; `assets/8x/` and `assets/4x/` hold the generated HD copies, `assets/normals/` the terrain normal maps.
- `tools/` - asset decoders, upscaler and normal-map generator, web build and deployment scripts, macOS/Windows/Linux packaging tools.
- `docs/port-plan.md` - architecture and port plan.

The original game and assets are copyright Alley Labs. This is a free, non-commercial love letter and fan port of the 2009 iOS classic.
