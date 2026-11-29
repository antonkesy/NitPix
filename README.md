<div align="center">

# NitPix

**Compare up to four images or videos, pixel by pixel.**

Synced views, a pixel inspector that shows the coded values, HDR-aware display, scopes and error maps,<br>
and PSNR · SSIM · MS-SSIM · FLIP · ΔE · VMAF · XPSNR for every frame, in the app or from the command line.

[![CI](https://github.com/antonkesy/NitPix/actions/workflows/ci.yml/badge.svg)](https://github.com/antonkesy/NitPix/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/antonkesy/NitPix?include_prereleases&sort=semver)](https://github.com/antonkesy/NitPix/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platforms](https://img.shields.io/badge/platform-Linux%20%7C%20Windows-informational)
![Rust](https://img.shields.io/badge/rust-1.95%2B%20%C2%B7%202024%20edition-orange?logo=rust)
![FFmpeg](https://img.shields.io/badge/FFmpeg-8.x-green?logo=ffmpeg)
![GPU](https://img.shields.io/badge/GPU-wgpu%20%C2%B7%20Vulkan%20%7C%20DX12-purple)

<img src="docs/images/hero.webp" alt="NitPix comparing a reference clip with x264, x265 and SVT-AV1 encodes in a 2×2 grid, with per-frame metrics and a PSNR graph" width="100%">

</div>

## Highlights

- **Compare four sources at once.** Single view (flip with <kbd>1</kbd>–<kbd>4</kbd>), side by side, stacked, 2×2 grid, a draggable vertical, horizontal or diagonal split, or a difference view. Zoom from 1/16× to 64× (pixel grid from 8×) with a loupe for a closer look, pan and play in sync at 1/8× to 8×, loop an A–B range. Sources with different frame rates line up by timestamp; different resolutions are mapped onto the reference without resampling.
- **See where it differs.** Difference as color, heat map, signed, squared or relative error, or as a per-pixel SSIM or FLIP map. Histogram, waveform, RGB/YCbCr parade, vectorscope and an error histogram of any frame or region, with mean, min, max and standard deviation.
- **See the real samples.** The inspector shows each plane's code value at native bit depth (and which chroma sample a pixel uses), normalized values, linear RGB, luminance in cd/m², display RGB, the difference to the reference and a 5×5 or 9×9 neighbourhood. Pin a pixel and step through frames.
- **Color done explicitly.** YUV 4:2:0 / 4:2:2 / 4:4:4 at 8–12 bit, NV12/P010, RGB(A) up to 16 bit, float EXR. BT.709 and BT.2020, PQ and HLG with tone mapping and an exposure slider, R/G/B/A/Y/U/V/luma channel views, per-source overrides for primaries, transfer, matrix and range. Nothing is converted without saying so.
- **Metrics you can trust.** Per-frame PSNR, SSIM, MS-SSIM, FLIP (LDR and HDR) and ΔE (CIEDE2000, or ITP for HDR) on the GPU, plus VMAF (default, NEG or 4K model), CAMBI banding and XPSNR through FFmpeg, each checked against its reference tool (see [Accuracy](#accuracy)). Average, min, max and the worst frames, a graph that seeks on click, a region of interest, and CSV or JSON export, also without a window (`nitpix metrics`).
- **Look into the bitstream.** Frame sizes and bitrate per source with keyframes marked, the picture type of every frame, and QP and motion-vector overlays where the decoder exports them (H.264, VP9, MPEG-2).
- **Fast decoding.** Hardware decoding (VAAPI, NVDEC, D3D11VA, D3D12VA) with software fallback; on Linux, VAAPI frames go to the GPU without a copy.
- **Files as they come.** Videos, raw YUV, PNG/TIFF/EXR stills and image sequences (a folder or `shot_%04d.png`); a file that changes on disk is reloaded. Export each source's frame as shown (PNG), as coded (Y4M or 16-bit PNG) and as linear light (EXR).
- **Sessions and shortcuts.** Save and reopen everything (sources, offsets, overrides, layout, view, metrics) as JSON; every view mode and playback action has a key (<kbd>F1</kbd> lists them).

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/images/difference.webp" alt="Difference view: heat map of the x264 encode's error, amplified 4×"></td>
    <td width="50%"><img src="docs/images/split.webp" alt="Diagonal split at 4× zoom: reference against an SVT-AV1 encode"></td>
  </tr>
  <tr>
    <td><b>Difference heat map.</b> |reference − x264| per pixel, amplified 4×, with the per-frame metrics.</td>
    <td><b>Split view.</b> Reference against SVT-AV1 at 4× zoom, divided diagonally.</td>
  </tr>
  <tr>
    <td><img src="docs/images/flip_map.webp" alt="FLIP error map of the x264 encode in the magma colormap, with the metrics panel showing ΔE and the worst frames"></td>
    <td><img src="docs/images/scopes.webp" alt="The reference with the YCbCr parade and per-channel statistics in the Scopes tab"></td>
  </tr>
  <tr>
    <td><b>FLIP map.</b> Where NVIDIA's FLIP sees the x264 encode differ, per pixel, as its reference tool colors it.</td>
    <td><b>Scopes.</b> Y/Cb/Cr parade of the frame with mean, min, max and standard deviation per channel.</td>
  </tr>
  <tr>
    <td colspan="2"><img src="docs/images/inspector.webp" alt="Side by side at 16× with the pixel grid and a pinned pixel; the inspector shows code values, linear light and the neighbourhood"></td>
  </tr>
  <tr>
    <td colspan="2"><b>Pixel inspector.</b> 16× with the pixel grid; the pinned pixel's Y/U/V codes, chroma sample, linear RGB, cd/m² and its 5×5 neighbourhood, for every source.</td>
  </tr>
</table>

<sub>Test content: FFmpeg's <code>mandelbrot</code> source at 1080p, encoded with x264, x265 and SVT-AV1 at low quality.</sub>

## Accuracy

Every metric is tested against the tool it is defined by, frame by frame, on the GPU and on a CPU reference ([N-05](docs/spec.md)):

| Metric | Reference | Largest difference in the tests |
|---|---|---|
| PSNR | FFmpeg `psnr` | 2.3 × 10⁻⁶ dB |
| SSIM | FFmpeg `ssim` | 6 × 10⁻⁷ |
| MS-SSIM | libvmaf `float_ms_ssim` | 5 × 10⁻⁷ |
| FLIP | NVIDIA's reference implementation | identical means (LDR 0.159693, HDR 0.283547) |
| ΔE (CIEDE2000) | Sharma, Wu & Dalal's 34 test pairs | < 5 × 10⁻⁵ |
| VMAF (default, NEG, 4K), CAMBI | libvmaf through FFmpeg | identical |
| XPSNR | FFmpeg `xpsnr` | identical |

Identical frames give PSNR ∞ (exported as `inf`); averages are computed from the mean MSE, as FFmpeg does.

## Install

Download the archive for your platform from the [releases page](https://github.com/antonkesy/NitPix/releases), unpack it and run `nitpix` (Linux) or `nitpix.exe` (Windows).

| | Linux x86_64 | Windows x64 |
|---|---|---|
| Archive | `nitpix-<version>-linux-x86_64.tar.gz` | `nitpix-<version>-windows-x64.zip` |
| Needs | glibc 2.35+ (Ubuntu 22.04, Debian 12, RHEL 9 or newer) and a Vulkan driver | a DirectX 12 GPU driver |

Both bundle an LGPL build of FFmpeg 8. `NITPIX_FFMPEG_DIR=/path/to/lib` uses another FFmpeg 8.x instead, e.g. a GPL build with more codecs.

## Usage

```sh
nitpix reference.mkv encoded.mkv                    # compare two files side by side
nitpix --layout grid a.mp4 b.mp4 c.mp4 d.mp4        # four in a grid
nitpix --layout diff --zoom 4 ref.png test.png      # difference heat map at 4×
nitpix --session comparison.json                    # reopen a saved session
nitpix renders/ reference_%04d.exr                  # two image sequences (24 fps, adjustable)
nitpix metrics ref.mkv a.mkv b.mkv --out m.json     # metrics without a window
nitpix metrics ref.mkv a.mkv --metrics psnr,ssim,vmaf,cambi,xpsnr --vmaf-model neg --out m.csv
```

Drop files onto the views to open them; raw `.yuv` files ask for size, pixel format and frame rate.

| Keys | |
|---|---|
| <kbd>Space</kbd> <kbd>←</kbd> <kbd>→</kbd> <kbd>Home</kbd> <kbd>End</kbd> | play / pause, step, jump |
| <kbd>1</kbd>–<kbd>4</kbd>, <kbd>Shift</kbd>+<kbd>1</kbd>–<kbd>4</kbd> | show source n, make it the reference |
| <kbd>S</kbd> <kbd>B</kbd> <kbd>Shift</kbd>+<kbd>B</kbd> <kbd>G</kbd> <kbd>P</kbd> <kbd>D</kbd> | single, side by side, stacked, grid, split, difference |
| <kbd>X</kbd> <kbd>M</kbd> (or hold <kbd>Alt</kbd>) | swap split sides or difference order, loupe |
| <kbd>,</kbd> <kbd>.</kbd> <kbd>/</kbd> | slower, faster, normal speed |
| <kbd>F</kbd> <kbd>N</kbd> <kbd>+</kbd> <kbd>−</kbd> | fit, 1:1, zoom |
| <kbd>[</kbd> <kbd>]</kbd> <kbd>L</kbd> | loop A, loop B, loop on/off |
| <kbd>C</kbd> <kbd>E</kbd> <kbd>T</kbd> | next channel, reset exposure, tone mapping |
| <kbd>Ctrl</kbd>+drag | draw the metrics region |
| <kbd>Ctrl</kbd>+<kbd>S</kbd> / <kbd>O</kbd> / <kbd>E</kbd> / <kbd>F</kbd>, <kbd>F12</kbd> | save / open session, export metrics, export frames, screenshot |
| <kbd>F1</kbd> | all shortcuts |

## Build from source

Needs Rust stable, a Vulkan (Linux) or DX12 (Windows) driver, and libclang 21 or older for the FFmpeg bindings.

```sh
cargo xtask fetch-ffmpeg        # the pinned FFmpeg 8.1.3 LGPL build, into .ffmpeg/
just run a.mkv b.mkv            # or: cargo run -p nitpix-app --release -- a.mkv b.mkv
```

To try it on something, `just demo` opens a reference clip and its x264, x265 and SVT-AV1 encodes in a 2×2 grid with metrics, as in the screenshot above. The first time, it encodes them with `just examples` (needs an FFmpeg with libx264, libx265 and libsvtav1).

The [justfile](justfile) runs cargo through `scripts/with-libclang`, which finds a suitable libclang (`LIBCLANG_PATH`, a system LLVM 21–18, or the one the Nix flake pins); `just` lists every recipe. On Arch: `pacman -S clang21`. `nix develop` gives a shell with the pinned toolchain and all tools.

<details>
<summary><b>Development: CI, Windows, releases</b></summary>

- **Lints:** `just lint` runs the static checks: fmt, clippy with the strict workspace lints, rustdoc, the MSRV check (when rustup has that toolchain), typos, taplo, cargo-shear, shellcheck, `just --fmt`, actionlint and zizmor. The Nix devShell has every tool (D-99).
- **CI checks:** `cargo xtask ci` (or `just ci`) runs what GitHub CI runs: the lints, build, tests and `cargo deny`; `--coverage` runs the tests through cargo-llvm-cov. `just coverage` writes an HTML coverage report. GPU tests run on the software adapter (lavapipe: `vulkan-swrast` on Arch, `mesa-vulkan-drivers` on Debian/Ubuntu); `--any-adapter` uses your GPU. With cargo-xwin installed it also runs clippy for the Windows target, so Linux-only code is caught without a Windows machine.
- **Hardware tests:** `just test-hw` expects hardware decoding and zero-copy on your GPU.
- **Windows from Linux:** `cargo xtask win-test` cross-compiles the tests and runs them on a Windows machine over SSH; `cargo xtask win-deploy` unpacks a release build there. Configure the machine in `.cargo/xtask.toml` (see `.cargo/xtask.toml.example`).
- **Nix:** on non-NixOS hosts, binaries built inside `nix develop` can't load the host's GPU drivers and run on lavapipe; build the app outside it to use the real GPU.
- **Releases:** `cargo xtask package` builds the release archive for the current platform. Pushing a `v*` tag that matches the workspace version builds both archives and publishes a GitHub release.

</details>

## Project status

Early development, built milestone by milestone from the [spec](docs/spec.md): decoding and playback, multi-source comparison, still images, color and HDR, zero-copy on Linux, metrics and the difference view, export, sessions and shortcuts, scopes and error maps, viewing aids and codec overlays, more metrics, and the command line, sequences, reload and frame export are done. Still open: zero-copy on Windows and on NVIDIA under Linux, which wait for test hardware. Each [milestone note](docs/milestones/) says what was verified on which hardware; [decisions.md](docs/decisions.md) records the choices made along the way.

NitPix only analyses: it never generates or alters images. Variants to compare are made with other tools and opened as files.

## License

MIT, see [LICENSE](LICENSE). Release archives bundle FFmpeg under the LGPL; its license, source and the notices for all Rust dependencies ship with them.
