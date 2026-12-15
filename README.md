# WFinfo-rs

A Linux-compatible version of the [WFinfo](https://github.com/WFCD/WFinfo/) tool for Warframe, written in Rust. This project is a fork of [knoellle/wfinfo-ng](https://github.com/knoellle/wfinfo-ng).

WFinfo-rs helps you determine the value of relic rewards in real-time by capturing your screen, performing OCR (Optical Character Recognition) to detect item names, and looking up their current platinum and ducat values.

> **Renamed from wfinfo-ng in 0.5.** The command is now `wfinfo-rs`, the AUR packages are `wfinfo-rs` / `wfinfo-rs-bin`, and the environment variables start with `WFINFO_RS_`. On first start, `~/.config/wfinfo-ng`, `~/.local/share/wfinfo-ng` and `~/.cache/wfinfo-ng` are moved to their `wfinfo-rs` names, so your config and inventory carry over.

## Features

- **Relic Reward Detection**: Automatically detects when you are on a reward screen by monitoring `EE.log`.
- **OCR Integration**: Uses Xberg Tesseract to read item names from screenshots.
- **Value Lookup**: Displays platinum and ducat values for each detected item.
- **Transparent Overlay**: Real-time overlay showing reward values directly over the game window.
- **Multi-Server Support**: Screen capture works on both X11 and Wayland (via `xcap`). Global hotkeys (`global-hotkey`) and the `wfinfo-rs ability-timer` key listener (`rdev`) currently require X11 (or XWayland). Under Wayland the overlays are drawn on a layer surface (`zwlr_layer_shell_v1`) where the compositor offers one (KWin, Hyprland, Sway and other wlroots compositors, niri, COSMIC; not GNOME). The layer surface goes on the monitor the game is on, which is found by matching XWayland's monitor names to the Wayland outputs. Elsewhere they are X11 windows. With a layer shell the UI then runs as a native Wayland window; without one it runs through XWayland when that is available.
- **Prime Inventory**: Track owned prime parts and mastered sets in the *Inventory* window. Rewards show how many of a part you own versus how many the set needs and mark parts you still need. Use `+1` in the last capture result to add a reward you picked.
- **Manual Trigger**: Trigger detection manually with a customizable hotkey (default: `F12`).
- **Auto add**: Ported from WFinfo's *Auto Add*. When it is on, each relic reward screen of a mission is queued with the reward you picked: the card you clicked, or the best pick if you clicked none. When the mission ends, the *Auto add* window opens. *Save* adds the selected prime part to your inventory, and *Dismiss* drops the row. The window opens by itself only when the game log is set. Turn Auto add on in *Settings › Detection* (`auto_add`), or with the toggle in the main window until restart. Finding the clicked card needs X11 or XWayland.
- **Snap-it**: Inspired by WFinfo's Snap-it. Open the in-game inventory and press `Shift+F12` to get the value of every prime part on the screen. The *Snap-it* window lists the parts with their stack counts, platinum and ducat values, and compares the counts with your inventory; *Apply to inventory* sets the counts of the checked parts. Labels with the values are also drawn over the item tiles, in a transparent window that stays on top of the game.
- **UI Theme Support**: Supports various Warframe UI themes (Vitruvian, Stalker, Baruuk, Corpus, etc.).

## Install

### Arch Linux (AUR)

```bash
yay -S wfinfo-rs       # builds from source, links the system Tesseract
yay -S wfinfo-rs-bin   # prebuilt binary from the latest release
```

Both packages install the `wfinfo-rs` binary (the app and its [tools](#tools)), plus a desktop entry. OCR data comes from `tesseract-data-eng` (`/usr/share/tessdata`).

### Prebuilt binaries

Every release on [GitLab](https://gitlab.com/kriblin-tools/wfinfo-rs/-/releases) (and the GitHub mirror) has a `wfinfo-rs-<version>-x86_64-linux.tar.gz` with Tesseract statically linked. You still need the English language data: install your distribution's `tesseract-data-eng` / `tesseract-ocr-eng` package or run `update.sh` next to the binaries.

For Windows there is a `wfinfo-rs-<version>-x86_64-windows.zip`. It is self-contained and needs no extra DLLs. Unpack it and run `update.bat` in that folder once, which downloads the language data into `tessdata\` next to `wfinfo-rs.exe`.

## Building from Source

### Prerequisites

To build and run WFinfo-rs, you need the following system dependencies:

- **Rust**: Edition 2024 (stable recommended). Install via [rustup.rs](https://rustup.rs).
- **Xberg Tesseract OCR**: Required for OCR processing. Ensure English language data (`tessdata/eng.traineddata`) is installed.
- **libxrandr**: Required for X11 screenshot capturing.
- **curl**: Optional; only needed if you use the helper scripts to download Tesseract OCR language data.

### Steps

1.  **Clone the repository**:
    ```bash
    git clone https://gitlab.com/kriblin-tools/wfinfo-rs.git
    cd wfinfo-rs
    ```

2.  **Setup Tesseract data**:
    The application downloads item price and metadata files from WarframeStat.us automatically when they are missing. Tesseract OCR data must be present in `tessdata/` or installed on the system. You can use the helper script:
    - **Linux/macOS**:
      ```bash
      sh update.sh
      ```
    - **Windows**:
      ```batch
      update.bat
      ```
    *Note: Item data is stored in the app cache by default. Custom `prices.json` and `filtered_items.json` paths can still be configured.*

3.  **Build the project**:
    ```bash
    cargo build --release
    ```
    This downloads and statically links Tesseract/Leptonica. To link the Tesseract installed on your system instead (needs its development files and `pkg-config`):
    ```bash
    cargo build --release --no-default-features --features system-tesseract
    ```

4.  **Install the binary**:
    ```bash
    cargo install --path .
    ```

### Cross-compiling for Windows

The Windows binary can be built on Linux with MinGW-w64 (Arch: `mingw-w64-gcc`, Debian/Ubuntu: `mingw-w64`), `cmake`, `make` and the Rust target:

```bash
rustup target add x86_64-pc-windows-gnu
packaging/cross-env-windows-gnu.sh cargo build --release --target x86_64-pc-windows-gnu
# or the release zip: packaging/make-release-tarball.sh --target x86_64-pc-windows-gnu
```

The script points the Tesseract build at the MinGW compilers, provides the `mingw32-make` that build expects, and links the C++ runtime statically. `source` it to set up the current shell instead. The tests run under wine with `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=wine` added to `cargo test --target x86_64-pc-windows-gnu`.

Experimental: [cargo-xwin](https://github.com/rust-cross/cargo-xwin) (with `clang-cl`/`lld-link`) builds the MSVC target with `cargo xwin build --release --target x86_64-pc-windows-msvc`, or a zip with `make-release-tarball.sh --target x86_64-pc-windows-msvc`. cargo-xwin downloads the MSVC CRT and Windows SDK, which means accepting Microsoft's license. That `.exe` also needs the Visual C++ Redistributable, because Tesseract is built against the DLL CRT.

## Usage

### Running the Application

WFinfo-rs needs access to Warframe's `EE.log` file to detect reward screens automatically. On most Linux systems (via Steam/Proton), it is located at:
`~/.local/share/Steam/steamapps/compatdata/230410/pfx/drive_c/users/steamuser/AppData/Local/Warframe/EE.log`

Run `wfinfo-rs` (optionally specifying the log path):
```bash
wfinfo-rs --game-log-file-path /path/to/EE.log
```

If the log file is at the default location, you can simply run:
```bash
wfinfo-rs
```

### Controls
- **F12**: Manually trigger screen capture and reward detection.
- **Shift+F12**: Snap-it on the inventory screen.

### Configuration

WFinfo-rs uses a TOML configuration file located at `~/.config/wfinfo-rs/config.toml`.

| Option | CLI Argument | Description | Default |
| :--- | :--- | :--- | :--- |
| `game_log_file_path` | `-g`, `--game-log-file-path` | Path to Warframe's `EE.log` | Auto-detected |
| `window_name` | `-w`, `--window-name` | Title of the Warframe window | `Warframe` |
| `hotkey` | `--hotkey` | Hotkey for manual detection | `F12` |
| `snapit_hotkey` | `--snapit-hotkey` | Hotkey for Snap-it on the inventory screen | `shift+F12` |
| `capture_delay_ms` | `--capture-delay-ms` | Delay (ms) after event before capturing | `1500` |
| `prices_file_path` | N/A | Optional custom path for WarframeStat.us price data | App cache |
| `items_file_path` | N/A | Optional custom path for WarframeStat.us filtered item data | App cache |
| `inventory_file_path` | N/A | Optional custom path for the inventory (owned parts, mastered sets) | `~/.local/share/wfinfo-rs/inventory.json` |
| `log_level` | `--log-level` | Logging level (error, warn, info, debug, trace) | `info` |
| `log_timestamps` | `-l`, `--log-timestamps` | Enable timestamps in logs | `false` |
| `auto_add` | N/A | Queue relic rewards to add the picked one to the inventory | `false` |

### Environment Variables
- `WFINFO_RS_LOG`: Overrides the logging level (e.g., `WFINFO_RS_LOG=debug`).
- `WFINFO_RS_STYLE`: Controls terminal output styling (e.g., `WFINFO_RS_STYLE=always`).
- `WFINFO_RS_BACKEND`: `wayland` always runs the UI as a native Wayland window, and `x11` always through XWayland. By default the UI is native when the overlays are on a layer surface, and on XWayland otherwise. Without a layer shell, native Wayland overlays cannot stay on top or line up with the game.
- `WFINFO_RS_OVERLAY`: `auto` (default) draws the overlays on a Wayland layer surface when the compositor offers one, and as X11 windows otherwise. `layer-shell` does the same but warns when there is no layer shell. `x11` always uses X11 windows.

## Project Structure

- `src/lib.rs`: Core library defining modules for database, OCR, and models.
- `src/bin/main.rs`: Main entry point for the `wfinfo-rs` binary (CLI + Overlay).
- `src/ocr/`: Xberg Tesseract OCR integration and image preprocessing.
- `src/database/`: Database loading and fuzzy item searching logic.
- `src/ui/`: Egui-based main window, settings UI and the transparent overlay HUD.
- `src/theme/`: Detection logic for different Warframe UI color themes.
- `src/snapit/`: Snap-it: reading item names and counts from the inventory screen.
- `update.sh` / `update.bat`: Optional helper scripts for downloading Tesseract OCR language data.

## Tools

The tools share the `wfinfo-rs` binary with the app and run as subcommands (`wfinfo-rs help <tool>` shows their options):
- `wfinfo-rs settings`: Standalone settings window.
- `wfinfo-rs ability-timer <ability-key> <timeout>`: A small overlay to track ESO ability timeouts, e.g. `wfinfo-rs ability-timer 4 10` for Saryn's 4th.
- `wfinfo-rs relics <lith|meso|neo|axi|tracedump> [count]`: Calculates and displays relic values, e.g. `wfinfo-rs relics neo 2`.

Up to 0.3 these were separate binaries (`wfinfo-settings`, `wfinfo-ability-timer`, `wfinfo-relics`). Merging them into one binary avoids shipping the GUI and OCR libraries several times and cuts the installed size by more than half.

Development tools (built from source, not packaged). They need the `dev-tools` feature, e.g. `cargo run --release --features dev-tools --bin snapit -- <args>`, so `cargo install` leaves them out:
- `theme_tune`: Debugging tool for tuning UI theme detection and color ranges (not packaged).
- `image`: Tool to batch process images for OCR verification and labeling (not packaged).
- `snapit`: Runs Snap-it on inventory screenshots; `--write-labels` writes the results to `labels.json` next to the images, to be checked and used as test data (not packaged).

## Testing

Run the test suite using Cargo:
```bash
cargo test
```
- **Unit Tests**: Found within individual module files.
- **Integration Tests**: OCR verification using images in `test-images/` (reward screens) and `test-images/snapit/` (inventory screens for Snap-it).

The test images are stored with [Git LFS](https://git-lfs.com/). Fetch them before running the OCR tests:
```bash
git lfs install
git lfs pull
```

## Releasing

1. Bump `version` in `Cargo.toml` (and run `cargo check` to update `Cargo.lock`), commit and merge to `master`.
2. Tag and push: `git tag -a v0.2.0 -m "Release notes…" && git push origin v0.2.0`.
   The tag must match the `Cargo.toml` version. Tags like `v0.3.0-rc1` create pre-releases without touching the AUR.
3. CI then:
   - builds `wfinfo-rs-<version>-x86_64-linux.tar.gz` and the cross-compiled `wfinfo-rs-<version>-x86_64-windows.zip`, uploads them to the GitLab package registry and creates the GitLab release (the tag message becomes the description);
   - on GitHub (tags pushed or mirrored there), creates a GitHub release with the same archives;
   - for stable tags, updates `pkgver`/checksums/`.SRCINFO` of the [`packaging/aur`](packaging/aur) PKGBUILDs and pushes them to the AUR (`packaging/aur/update.sh`).

AUR publishing needs a protected, masked CI/CD variable `AUR_SSH_PRIVATE_KEY_B64` in GitLab: a private key whose public key is registered with the AUR maintainer account, base64-encoded on one line (`base64 -w0 < ~/.ssh/aur_ci`) because GitLab cannot mask values that contain line breaks. Protect `v*` tags so that only tag pipelines can read it. Without the variable, the `aur-publish` job is skipped.

## License

This project is licensed under the **GNU General Public License v3.0** - see the [LICENSE](LICENSE) file for details.

## Acknowledgments

- This project is a fork of [knoellle/wfinfo-ng](https://github.com/knoellle/wfinfo-ng).
- Inspired by the [WFinfo](https://github.com/WFCD/WFinfo/) project by the WFCD team.
- Item and price data provided by [WarframeStat.us](https://warframestat.us/).
