# WFinfo-ng

A Linux-compatible version of the [WFinfo](https://github.com/WFCD/WFinfo/) tool for Warframe, written in Rust. This project is a fork of [knoellle/wfinfo-ng](https://github.com/knoellle/wfinfo-ng).

WFinfo-ng helps you determine the value of relic rewards in real-time by capturing your screen, performing OCR (Optical Character Recognition) to detect item names, and looking up their current platinum and ducat values.

## Features

- **Relic Reward Detection**: Automatically detects when you are on a reward screen by monitoring `EE.log`.
- **OCR Integration**: Uses Kreuzberg Tesseract to read item names from screenshots.
- **Value Lookup**: Displays platinum and ducat values for each detected item.
- **Transparent Overlay**: Real-time overlay showing reward values directly over the game window.
- **Multi-Server Support**: Screen capture works on both X11 and Wayland (via `xcap`). Global hotkeys (`global-hotkey`) and the `ability-timer` key listener (`rdev`) currently require X11 (or XWayland).
- **Manual Trigger**: Trigger detection manually with a customizable hotkey (default: `F12`).
- **UI Theme Support**: Supports various Warframe UI themes (Vitruvian, Stalker, Baruuk, Corpus, etc.).

## Prerequisites

To build and run WFinfo-ng, you need the following system dependencies:

- **Rust**: Edition 2024 (stable recommended). Install via [rustup.rs](https://rustup.rs).
- **Kreuzberg Tesseract OCR**: Required for OCR processing. Ensure English language data (`tessdata/eng.traineddata`) is installed.
- **libxrandr**: Required for X11 screenshot capturing.
- **curl**: Optional; only needed if you use the helper scripts to download Tesseract OCR language data.

## Installation

1.  **Clone the repository**:
    ```bash
    git clone https://gitlab.com/kriblin-tools/wfinfo-ng.git
    cd wfinfo-ng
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

4.  **Install the binary**:
    ```bash
    cargo install --path .
    ```

## Usage

### Running the Application

WFinfo-ng needs access to Warframe's `EE.log` file to detect reward screens automatically. On most Linux systems (via Steam/Proton), it is located at:
`~/.local/share/Steam/steamapps/compatdata/230410/pfx/drive_c/users/steamuser/AppData/Local/Warframe/EE.log`

Run `wfinfo` (optionally specifying the log path):
```bash
wfinfo --game-log-file-path /path/to/EE.log
```

If the log file is at the default location, you can simply run:
```bash
wfinfo
```

### Controls
- **F12**: Manually trigger screen capture and reward detection.

### Configuration

WFinfo-ng uses a TOML configuration file located at `~/.config/wfinfo-ng/config.toml`.

| Option | CLI Argument | Description | Default |
| :--- | :--- | :--- | :--- |
| `game_log_file_path` | `-g`, `--game-log-file-path` | Path to Warframe's `EE.log` | Auto-detected |
| `window_name` | `-w`, `--window-name` | Title of the Warframe window | `Warframe` |
| `hotkey` | `--hotkey` | Hotkey for manual detection | `F12` |
| `capture_delay_ms` | `--capture-delay-ms` | Delay (ms) after event before capturing | `1500` |
| `prices_file_path` | N/A | Optional custom path for WarframeStat.us price data | App cache |
| `items_file_path` | N/A | Optional custom path for WarframeStat.us filtered item data | App cache |
| `log_level` | `--log-level` | Logging level (error, warn, info, debug, trace) | `info` |
| `log_timestamps` | `-l`, `--log-timestamps` | Enable timestamps in logs | `false` |

### Environment Variables
- `WFINFO_LOG`: Overrides the logging level (e.g., `WFINFO_LOG=debug`).
- `WFINFO_STYLE`: Controls terminal output styling (e.g., `WFINFO_STYLE=always`).

## Project Structure

- `src/lib.rs`: Core library defining modules for database, OCR, and models.
- `src/bin/main.rs`: Main entry point for the `wfinfo` binary (CLI + Overlay).
- `src/ocr/`: Kreuzberg Tesseract OCR integration and image preprocessing.
- `src/database/`: Database loading and fuzzy item searching logic.
- `src/ui/`: Egui-based main window, settings UI and the transparent overlay HUD.
- `src/theme/`: Detection logic for different Warframe UI color themes.
- `update.sh` / `update.bat`: Optional helper scripts for downloading Tesseract OCR language data.

## Utility Binaries

The project includes several specialized tools:
- `theme_tune`: Debugging tool for tuning UI theme detection and color ranges.
- `ability-timer`: A small overlay tool to track ESO ability timeouts.
- `relics`: CLI tool to calculate and display potential relic values.
- `image`: Tool to batch process images for OCR verification and labeling.

## Testing

Run the test suite using Cargo:
```bash
cargo test
```
- **Unit Tests**: Found within individual module files.
- **Integration Tests**: OCR verification using images in `test-images/`.

The test images are stored with [Git LFS](https://git-lfs.com/). Fetch them before running the OCR tests:
```bash
git lfs install
git lfs pull
```

## License

This project is licensed under the **GNU General Public License v3.0** - see the [LICENSE](LICENSE) file for details.

## Acknowledgments

- This project is a fork of [knoellle/wfinfo-ng](https://github.com/knoellle/wfinfo-ng).
- Inspired by the [WFinfo](https://github.com/WFCD/WFinfo/) project by the WFCD team.
- Item and price data provided by [WarframeStat.us](https://warframestat.us/).
