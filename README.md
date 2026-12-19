<p align="center">
  <img src="assets/velox-icon.png" alt="Velox Icon" width="148" height="148" />
</p>

<h1 align="center">Velox</h1>

<p align="center">
  A fast, lightweight, open-source GUI file transfer utility for Linux and Windows — powered by Rust.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-2024%20Edition-orange?logo=rust" alt="Rust" />
  <img src="https://img.shields.io/badge/UI-iced%200.14-22D3EE" alt="Iced 0.14" />
  <img src="https://img.shields.io/badge/Integrity-BLAKE3-22C55E" alt="BLAKE3" />
  <img src="https://img.shields.io/badge/Platform-Linux%20%7C%20Windows-38BDF8" alt="Linux and Windows" />
  <img src="https://img.shields.io/badge/License-MIT-blue" alt="MIT License" />
</p>

---

Default file copy dialogs on Windows and Linux struggle with thousands of small files, lack flexible queue management, and often abort an entire batch over a single minor error. **Velox** brings TeraCopy-class reliability, modern OS-aware I/O fast paths, and built-in **BLAKE3** verification into a single fast native Rust desktop binary.

## Features

- **Fast, OS-Aware Transfers**
  - Adaptive workload splitting automatically separates small files (default `<= 256 KiB`) from large sequential media files.
  - **Linux**: Instant CoW reflinks (`FICLONE` on Btrfs/XFS/bcachefs), zero-copy chunked `copy_file_range`, and batched asynchronous `io_uring` small-file transfers with automatic fallback when restricted or cross-device.
  - **Windows**: Native Win32 `CopyFileExW` with cooperative progress callbacks, pause/cancel hooks, and buffered fallback.
  - Same-filesystem **Move** uses atomic `rename` when verification is off; when BLAKE3 verification is enabled, source files are **never deleted** until destination hashes match.
- **Built-in BLAKE3 Verification**
  - Optional post-copy verification using the native `blake3` crate with Rayon multi-threading.
  - Always reads destination bytes back from disk to catch silent storage corruption.
  - On-demand **Verify Now** for completed jobs and standard `.b3sum` checksum manifest export.
- **Smart Queue & Resilient Error Handling**
  - Queue multiple Copy/Move jobs, reorder queued jobs (`↑`/`↓`), Pause/Resume individual jobs or all jobs, and Cancel cleanly with automatic partial-file cleanup.
  - Per-file failures never abort the rest of the batch — inspect failed items, filter (`All` / `Active` / `Verified` / `Failed` / `Skipped`), skip files, and retry individual or all failed entries.
  - Interactive conflict resolution (`Overwrite`, `Auto-Rename`, `Skip`, `Overwrite All`, `Skip All`, `Cancel Job`) plus configurable policies (`Ask`, `Overwrite`, `Overwrite if newer`, `Skip`, `Auto-rename`).
- **Auto-Shutdown / Sleep on Completion**
  - Simple **"When all transfers finish"** checkbox supporting **Shut down PC**, **Sleep PC**, **Hibernate PC**, and **Close Velox** across Linux (`systemctl` / `loginctl`) and Windows (`InitiateSystemShutdownExW` / `SetSuspendState`).
  - Built-in configurable safety countdown (default 30s) with one-click **Cancel** and **Execute Now**.
- **Lightweight Native GUI & OS Integration**
  - Built with [`iced` 0.14](https://iced.rs) — low RAM footprint, single binary, Dark & Light themes, live throughput sparkline canvas, drag-and-drop staging, and paginated file table (smooth even with tens of thousands of files).
  - Single-instance IPC queue handoff (`Unix` domain socket on Linux / loopback TCP on Windows).
  - One-click user-level context-menu integration (no admin/root required) for **KDE Dolphin**, **GNOME Nautilus**, **XDG Desktop Entry**, and **Windows Explorer**.
  - Optional `--headless` CLI mode for scripting and overnight backups.

## OS-Aware I/O Matrix

| Workload | Linux | Windows | Fallback |
| --- | --- | --- | --- |
| Large file (`> 256 KiB`) | `FICLONE` reflink → chunked `copy_file_range` | `CopyFileExW` native I/O | Buffered chunked copy (optional single-pass BLAKE3) |
| Small-file burst (`<= 256 KiB`) | Parallel batched `io_uring` SQE/CQE ring | Multi-threaded native copy | Rayon parallel buffered copy |
| Move (same FS, no verify) | Atomic `rename` | Atomic `rename` | Copy → Verify → Remove source |
| Verification | Multi-threaded `blake3` + Rayon | Multi-threaded `blake3` + Rayon | — |

## Architecture

```text
velox/
├── assets/                   # Custom Velox icon (SVG, 512/256/64 PNG, multi-size ICO)
├── packaging/
│   ├── linux/                # XDG desktop entry, Dolphin service menu, Nautilus scripts
│   └── windows/              # Explorer context-menu .reg install/uninstall templates
└── crates/
    ├── velox-core/           # Pure Rust transfer engine, OS backends, BLAKE3, queue, power, integration
    └── velox-app/            # iced 0.14 GUI, sparkline canvas, clap CLI, IPC, headless runner
```

## Build & Run

### Prerequisites

- Rust toolchain (1.88+ recommended)
- **Linux**: `pkg-config`, fontconfig/freetype, X11 or Wayland runtime libraries (OpenGL/Vulkan optional — `tiny-skia` software fallback is built in)
- **Windows**: MSVC build tools (`x86_64-pc-windows-msvc`)

### Compile

```bash
# Release build (LTO + stripped single binary)
cargo build --release

# Launch the GUI
./target/release/velox
```

### CLI & Headless Examples

```bash
# Queue a copy in the running GUI (or open a new window)
velox copy ~/Photos ~/Documents --to /mnt/backup

# Run a verified copy directly in the terminal (exit code 0 on success)
velox --headless copy ./project --to /mnt/backup/project --verify true

# Move files with auto-rename on conflict and sleep when finished
velox --headless move ./exports --to /mnt/archive --conflict rename --on-complete sleep

# Check or install file-manager context menus
velox integration status
velox integration install
velox integration uninstall
```

### File-Manager Context Menus

You can install context menus directly from the **OS Integration** button inside the GUI, via `velox integration install`, or manually from the templates in [`packaging/`](packaging/):

- **KDE Dolphin (Plasma 5/6)**: [`packaging/linux/dolphin-velox.desktop`](packaging/linux/dolphin-velox.desktop) → `~/.local/share/kio/servicemenus/velox.desktop`
- **GNOME Nautilus**: [`packaging/linux/nautilus-copy.sh`](packaging/linux/nautilus-copy.sh) & [`packaging/linux/nautilus-move.sh`](packaging/linux/nautilus-move.sh) → `~/.local/share/nautilus/scripts/`
- **XDG Desktop & Icon**: [`packaging/linux/velox.desktop`](packaging/linux/velox.desktop) → `~/.local/share/applications/`
- **Windows Explorer (HKCU)**: [`packaging/windows/velox-context-menu.reg`](packaging/windows/velox-context-menu.reg) (and uninstall script [`packaging/windows/velox-context-menu-uninstall.reg`](packaging/windows/velox-context-menu-uninstall.reg))

## Running Tests

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Automated Beta Pre-Releases

Every push to `main`, `v*-beta*` tag, or manual workflow dispatch runs [`.github/workflows/beta-release.yml`](.github/workflows/beta-release.yml), which builds Linux (`x86_64-unknown-linux-gnu`: `.AppImage` + `.tar.gz`) and Windows (`x86_64-pc-windows-msvc`: `.msi` installer + portable `.zip`) packages in parallel with `Swatinem/rust-cache`, `mold` linking on Linux, and parallel LLVM codegen (`codegen-units=16`), then publishes a **Beta Pre-Release** with `SHA256SUMS.txt` to [GitHub Releases](https://github.com/x1cen/velox/releases).

## License

MIT © 2026 Joker — see [LICENSE](LICENSE).
