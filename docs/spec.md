# NitPix — Agent Spec

Nov 24, 2026 · @Anton · revised Nov 24, 2026 after review (see [decisions.md](decisions.md), D-01 to D-98)

## Overview

Build a cross-platform desktop tool (Linux and Windows) for comparing up to 4 images or videos at pixel level, with objective quality metrics.

**Analysis only.** NitPix compares images and videos and inspects every detail of them, exactly as decoded. It never generates or alters content: there are no upscalers, filters, encoders, ML models or processing plugins. Variants to compare (an upscaled, filtered or re-encoded version) are made with other tools and opened as files. (D-71)

Name: NitPix.

### In scope

- Image and video loading, synced multi-view comparison, pixel inspection
- Difference views and quality metrics (PSNR, SSIM, MS-SSIM, FLIP, VMAF, XPSNR, ΔE, CAMBI)
- Scopes, error and metric maps, codec internals (frame sizes, QP, motion vectors) as overlays
- Headless metric runs for automation, image sequences, frame export
- Correct handling of YUV, bit depth and HDR transfer functions

### Non-goals

- Generating, processing or encoding images or video: no upscalers, filters, encoders, ML models or processing plugins (D-71). Export is limited to screenshots and metrics.
- Cloud, accounts, or networking
- macOS (for now) and mobile platforms
- HDR display output (for now). HDR sources are always tone-mapped to an SDR display (R-15). (D-27)

## Platforms and releases

NitPix is public open source on GitHub. The first public release, v0.1, ships after M4: video comparison with metrics is the first version meant for daily use.

| Area | Tier 1: tested on real hardware every milestone | Tier 2: CI + community reports |
|---|---|---|
| OS | Linux x86_64, Windows x64 | — (macOS dropped for now) |
| GPU | Intel iGPU / Arc, NVIDIA | AMD: CI on software Vulkan / WARP, bugs fixed from user reports |

- Release artifacts on GitHub Releases, built by CI on a `v*` tag. No installers.
  - **Windows x64 zip:** `nitpix.exe`, the LGPL FFmpeg DLLs in an `ffmpeg\` subfolder (not next to the exe, see D-02), licenses.
  - **Linux x86_64 tarball:** binary, LGPL FFmpeg shared libs in `lib/` found via `$ORIGIN/lib` runpath, licenses. Built on the oldest supported Ubuntu runner (currently ubuntu-22.04, glibc 2.35); the glibc baseline is stated in the release notes. (D-29)
- Versioning: v0.1 after M4, then one minor version per milestone; the changelog is built from `docs/milestones/`.

## Agent working rules

1. Work one milestone at a time, in order. Do not start M(n+1) until every acceptance criterion of M(n) passes.
   - Criteria are tagged **[CI]** (checked automatically, on CI or a software adapter) or **[HW]** (needs real hardware or the Windows test machine).
   - When all [CI] criteria pass, the agent writes a [HW] checklist with the exact commands into `docs/milestones/Mn.md` and stops for the maintainer to run it. M(n+1) starts after the maintainer signs off the [HW] items in that file. (D-12)
2. Each milestone ends with: `cargo build` on both CI targets (Linux, Windows), `cargo clippy -- -D warnings`, `cargo test` green, and a short `docs/milestones/Mn.md` note on what was done, what was deferred, and the [HW] sign-off.
3. Requirement IDs (R-xx) go in commit messages and test names so coverage can be traced.
4. `unsafe` is allowed only in these modules (D-15):
   - `nitpix-gpu::interop` (HW frame import, wgpu-hal access);
   - `nitpix-media::ffmpeg` (raw `rsmpeg::ffi` calls: hw contexts, frame mapping, plane access, the FFmpeg loader).

   Each wraps its unsafe code in a safe API. Every other crate has `#![forbid(unsafe_code)]`. Every `unsafe` block gets a `// SAFETY:` comment.
5. Never block the UI thread on decode, texture upload or metrics. Anything over ~2 ms goes to a worker.
6. Never silently convert color. Every conversion (YUV→RGB, transfer function, bit depth) is an explicit, named step in code.
7. Ask before adding a dependency not listed in the stack (including the pre-approved list below). Prefer fewer crates.
8. If a requirement is ambiguous, pick the simplest reading, write it in `docs/decisions.md`, and continue.
9. Shaders are WGSL, in `crates/nitpix-gpu/shaders/`, each with a CPU reference implementation used in tests.

## Tech stack

Rust stable (2024 edition), one cargo workspace. Versions are pinned in `Cargo.lock`; check the latest crate releases at project start. egui-wgpu decides the wgpu major version; use the one it pins (eframe 0.37 → wgpu 30).

| Area | Choice | Notes |
|---|---|---|
| UI | egui + eframe (wgpu backend) | Docking via egui_dock |
| GPU | wgpu | Vulkan / DX12; WGSL shaders for display, diff, metrics |
| Decode | FFmpeg **8.x** via rsmpeg (`ffmpeg8` feature) | One pinned build everywhere: BtbN LGPL shared builds for Linux and Windows, used by CI, releases, `win-test` and `xtask fetch-ffmpeg` (D-01). Hardware decode: QSV, VAAPI, NVDEC, D3D11VA, D3D12VA, Vulkan |
| Still images | image, exr, tiff | AVIF via FFmpeg |
| Raw YUV / Y4M | FFmpeg `rawvideo` / `yuv4mpegpipe` demuxers | User gives width, height, pixel format, fps; passed as demuxer options. No own reader (D-26) |
| Metrics | Own WGSL compute (PSNR, SSIM, MS-SSIM, FLIP) | VMAF via FFmpeg's `libvmaf` filter (libavfilter, CPU), no separate libvmaf FFI (D-16) |
| Plotting | egui_plot | Per-frame metric graphs |
| Serialization | serde + serde_json | Session files and metric export; JSON only, no RON (D-28) |
| Errors / logs | thiserror, anyhow (bin only), tracing, tracing-subscriber (bin only, D-35) | |
| Concurrency | crossbeam-channel, rayon | No async runtime needed |
| CI | GitHub Actions: windows-latest, ubuntu-22.04 / ubuntu-latest | Pinned FFmpeg build fetched and bundled per platform |

**Pre-approved dependencies** (no need to ask, D-17): `ash` (Vulkan interop), `windows` (D3D12 / DXGI interop), `bytemuck`, `criterion` (dev), `toml` (xtask config), `cargo-deny` and `cargo-about` (tools).

## Architecture

The compositor and the metrics engine both read each source's decoded frames, in their native format.

### Crates

| Crate | Responsibility |
|---|---|
| nitpix-core | Frame, PixelFormat, ColorInfo, color math, source timing. No GPU, no FFmpeg (GPU and HW storage are opaque handles, see below) |
| nitpix-media | Demux, decode, frame index, frame cache, image loading, FFmpeg loader, libavfilter wrapper for VMAF. Raw FFmpeg calls in `nitpix-media::ffmpeg` |
| nitpix-gpu | wgpu device, texture upload, WGSL kernels (convert, display, diff, metrics), HW frame interop in `nitpix-gpu::interop` |
| nitpix-metrics | Metric API, CPU references, VMAF via `nitpix-media`'s libavfilter wrapper |
| nitpix-app | egui UI, sessions, input, export |

### Frame model

Every frame carries its format explicitly:

```rust
struct Frame {
    pts: Timestamp,            // rational, source time base
    width: u32, height: u32,
    format: PixelFormat,       // e.g. Yuv420P10, Rgba16F
    color: ColorInfo,          // primaries, transfer, matrix, range, chroma siting
    storage: FrameStorage,
}

enum FrameStorage {
    Cpu(Planes),               // owned plane buffers, native bit depth
    Gpu(GpuHandle),            // opaque; nitpix-gpu downcasts to its texture type
    HwSurface(HwHandle),       // opaque; nitpix-media / nitpix-gpu downcast (AVFrame ref, etc.)
}
// GpuHandle / HwHandle wrap Arc<dyn Any + Send + Sync>, so nitpix-core needs neither wgpu nor FFmpeg. (D-05)
```

**Native formats (D-03).**
- Frames keep their native format (e.g. Yuv420P10, limited range, PQ) from decoder to display and metrics.
- Every conversion (YUV→RGB, transfer function, bit depth) is an explicit, named step (rule 6). The display path shows which conversion it applies.
- Metrics read the decoded frames in their native format (see "Metrics" below).

### Threading

- One decode thread per source, bounded forward queue (8 frames).
- Per source, a background index pass demuxes the whole file once (PTS, DTS, keyframe flag, packet size). It gives exact frame count, frame-accurate seeking, VFR handling and R-37 packet info. Picture type comes from decoded frames. (D-19)
- Per source, a backward cache of recently decoded frames, bounded by a memory budget (default: one GOP), so frame step −1 doesn't re-decode from the keyframe every time. (D-20)
- Texture upload (copy path) runs on a worker through wgpu's `Queue`, which can be used from any thread. (D-21)
- Metrics worker computes per frame and pushes results to the UI over a channel.
- UI thread only draws.

### Hardware frames (zero-copy)

Decoded frames stay on the GPU on Linux and Windows.
- Up to M3, every platform uses the copy path (download to CPU, upload to wgpu). It stays as the fallback and as the reference in tests.
- Zero-copy sits behind `trait HwInterop`, one implementation per platform, built Linux first (M3a), then Windows (M3b).
- NVIDIA on Linux has no VAAPI. It uses FFmpeg's Vulkan Video decoder running on wgpu's own VkDevice, so frames are already VkImages and need no import.

**Linux, Intel / AMD (Vulkan backend):**
- Path: FFmpeg VAAPI decode → `av_hwframe_map` to `AV_PIX_FMT_DRM_PRIME` → DMA-BUF fd per plane → import into wgpu's VkDevice with `VK_EXT_external_memory_dma_buf` + `VK_EXT_image_drm_format_modifier` (via ash, through wgpu's `as_hal`) → wrap with `create_texture_from_hal`.
- Two-plane formats: if wgpu supports NV12 / P010 textures on the backend, they are sampled directly by the YUV→RGB shader. Otherwise each plane is imported as its own R8/RG8 (R16/RG16) image. (D-09)
- DRM modifiers: request surfaces with modifiers that have no aux/CCS plane. If only compressed modifiers are offered, use the copy path and log it. (D-10)
- M3a starts with a short spike comparing Vulkan Video decode on Mesa (ANV/RADV) with the VAAPI path. If Vulkan Video is good enough, one Vulkan path for all vendors replaces VAAPI + DMA-BUF. The result goes in `docs/decisions.md`. (D-11)

**Linux, NVIDIA (Vulkan Video):** wgpu's VkDevice must be created by NitPix, through ash and `Adapter::create_device_from_hal`:
- with the extensions and features FFmpeg's Vulkan hwcontext needs (`VK_KHR_video_queue`, `VK_KHR_video_decode_queue`, codec decode extensions, `synchronization2`, timeline semaphores);
- with a video-decode queue family.

The device is then passed to FFmpeg as an `AVVulkanDeviceContext`. FFmpeg and wgpu share queues on that device, synchronized through FFmpeg's `lock_queue` / `unlock_queue` callbacks. (D-08)

**Windows (DX12 backend):**
- FFmpeg D3D12VA decode runs on the same `ID3D12Device` wgpu uses (passed in via `AVD3D12VADeviceContext`) → `ID3D12Resource` per frame → wrapped with `create_texture_from_hal`.
- wgpu has no public API to wait on an external fence, so NitPix calls `ID3D12CommandQueue::Wait` on FFmpeg's decode fence through `as_hal` before the submit that reads the frame. (D-13)
- Fallback for QSV / D3D11VA: shared NT handle opened on the D3D12 device.

**Lifetime and sync:** the wrapped texture holds a reference to its AVFrame until the GPU work that reads it has finished (tracked by submission index), so the decoder never reuses a surface still in use.

Required device extensions/features are requested at wgpu device creation; if they are missing, log it and use the copy path.

### FFmpeg loading (D-02)

- NitPix links FFmpeg dynamically and checks at startup that the loaded `avcodec` major matches the build's major.
- It logs the loaded FFmpeg's version, configuration and path, and warns if an override was set but not used.
- "Bring your own FFmpeg" means an ABI-compatible build of the same major version.
- **Linux:** bundled libs are found via `$ORIGIN/lib` runpath. If `NITPIX_FFMPEG_DIR` (or the same setting in the settings file) is set, NitPix re-executes itself once at startup with `LD_LIBRARY_PATH` set to that directory, which takes precedence over the runpath.
- **Windows:** FFmpeg DLLs are delay-loaded (`/DELAYLOAD`). Before the first FFmpeg call, NitPix calls `SetDllDirectoryW` with the override directory or `<exe dir>\ffmpeg`. The bundled DLLs are not in the exe directory, so the app directory never wins over the override. (Verify in M1 that no FFmpeg data symbols are imported, since delay-load supports functions only.)

### Metrics (D-03, D-04, D-22 to D-25)

- Metrics run on the decoded frames in their native format, at native bit depth. Per-metric format rules (D-04):
  - PSNR-Y, SSIM, MS-SSIM and VMAF use the Y plane (and U/V where the metric reports them) of YUV sources.
  - PSNR-RGB and FLIP use RGB. For YUV sources that means an explicit, named YUV→RGB step.
  - For HDR sources, PSNR and SSIM run on code values (as FFmpeg does). FLIP uses LDR-FLIP for SDR and HDR-FLIP for PQ/HLG.
- SSIM implements FFmpeg's variant (x264-style 8×8 blocks, 4-pixel step), not the 11×11 Gaussian window. (D-22)
- MS-SSIM reference: libvmaf's `float_ms_ssim` feature. FLIP reference: NVIDIA's reference FLIP implementation (BSD-3-Clause), used in tests only. (D-23)
- Average PSNR over frames is computed from the mean MSE, as FFmpeg does, not by averaging per-frame PSNR. Min and max are per frame. (D-24)
- PSNR of identical frames (MSE 0) is +∞. The UI shows "∞", CSV writes `inf`, JSON writes the string `"inf"`. (D-25)
- With different frame rates, each reference frame at time *t* is compared with the frame each other source shows at *t* (largest PTS ≤ *t* after offset), the same rule the display uses. (D-14)

## Functional requirements

IDs are stable. M = milestone that delivers it.

| ID | Requirement | M |
|---|---|---|
| R-01 | Open images: PNG, JPEG, TIFF, EXR, AVIF, 8–16 bit, with alpha | M2 |
| R-02 | Open video: any FFmpeg demuxer/decoder, 8/10/12 bit, YUV 4:2:0 / 4:2:2 / 4:4:4 | M1a |
| R-03 | Open raw YUV/Y4M with user-given size, pixel format and fps (via FFmpeg's demuxers) | M1a |
| R-04 | Drag and drop files onto a slot; up to 4 slots | M1b |
| R-05 | Layouts: single, side-by-side (2), 2×2 grid (3–4) | M1b |
| R-06 | Split slider between 2 sources: vertical, horizontal, diagonal; draggable | M1b |
| R-07 | Flip mode: one view, number keys 1–4 switch source instantly | M1b |
| R-08 | Synced zoom and pan across all views; zoom 1/16× to 64×, nearest-neighbour above 1×, area filter (exact average of the covered source pixels, no mipmap blending) below 1× (D-07) | M1b |
| R-09 | Pixel grid overlay at ≥ 8× zoom | M1b |
| R-10 | Pixel inspector: value under cursor for every source, in source format (YUV or RGB, native bit depth) and display RGB. Until M3, display RGB uses the file's color tags or, if untagged, BT.709 limited range, and the inspector says which (D-34) | M1b |
| R-11 | Playback: play/pause, frame step ±1, scrub, loop A–B range. M1a: one source; M1b: synced across all slots | M1a / M1b |
| R-12 | Per-source frame offset and frame-rate alignment (by timestamp, not frame index): at time *t* each source shows its frame with the largest PTS ≤ *t* after offset | M1b |
| R-13 | Hardware decode where available, software fallback, chosen automatically | M1a |
| R-14 | Channel view: R, G, B, A, Y, U, V (source planes), computed luma (from display RGB, works for RGB sources too) (D-33) | M3 |
| R-15 | Transfer and gamut: sRGB, BT.709, BT.2020 PQ and HLG; tone map to SDR display; exposure slider | M3 |
| R-16 | Read color tags from the file; allow manual override per source | M3 |
| R-17 | Difference view: abs diff of 2 sources, amplification 1×–256×, heatmap colormap | M4 |
| R-18 | Metrics vs. a chosen reference: PSNR (Y and RGB), SSIM, MS-SSIM, FLIP, computed as in "Metrics" above | M4 |
| R-19 | VMAF for video (FFmpeg `libvmaf` filter, default model); hidden with a log line if the loaded FFmpeg lacks it | M4 |
| R-20 | Per-frame metric graph, click to seek; average, min, max | M4 |
| R-21 | Metrics on region of interest (rectangle) or full frame | M4 |
| R-22 | Export: screenshot of current view (PNG), metrics as CSV and JSON | M5 |
| R-23 | Session file (JSON): sources, layout, viewport, offsets, color overrides; reopen restores state exactly | M5 |
| R-24 | Keyboard shortcuts for all view modes and playback; shown in a help overlay | M5 |
| R-25 | *Removed (D-71):* per-slot processing pipeline | — |
| R-26 | *Removed (D-71):* live re-render on pipeline parameter changes | — |
| R-27 | *Removed (D-71):* one source in several slots with different pipelines | — |
| R-28 | *Removed (D-71):* WGSL scaler nodes | — |
| R-29 | *Removed (D-71):* downscale node | — |
| R-30 | *Removed (D-71):* FFmpeg filter node | — |
| R-31 | *Removed (D-71):* encode round-trip node | — |
| R-32 | *Removed (D-71):* encoder selection | — |
| R-33 | *Removed (D-71):* per-node encode and inference stats | — |
| R-34 | *Removed (D-71):* plugin nodes | — |
| R-35 | *Removed (D-71):* ONNX model node | — |
| R-36 | Media info panel per source: file, container, codec, profile/level, resolution, SAR/DAR, pixel format, bit depth, chroma subsampling and siting, primaries/transfer/matrix/range, HDR metadata (mastering display, MaxCLL/MaxFALL, HDR10+/Dolby Vision present), fps, frame count, duration, bitrate, decoder used (HW/SW and which API) | M1a |
| R-37 | Frame info for the current frame of every source: frame number, PTS/DTS, picture type (I/P/B), keyframe flag, packet size in bytes, frame side data | M1a |
| R-38 | Full pixel inspector, for every source at the cursor or a pinned pixel: coordinates, raw value per plane at native bit depth (incl. which chroma sample is used), normalized value, display RGB, linear-light RGB, luminance in nits for HDR, difference to the reference; 5×5 or 9×9 neighbourhood grid; pinned pixels stay pinned across frames and zoom | M3 |
| R-39 | *Removed (D-71):* media and pixel info per pipeline node | — |
| R-40 | Sources of different resolution are never pre-scaled to a common size. Each view samples its source's own pixel grid directly in one pass; synced zoom and pan map each source's grid onto the reference's by the size ratio, so all views show the same field of view (a 4K source next to a 1080p reference is minified 2× at reference 1:1). A per-source manual offset and scale override lets the user align them, or show a source at its own 1:1 (D-07) | M1b |
| R-41 | Metrics and difference view require equal resolution. Otherwise they are disabled with the reason shown (e.g. "1920×1080 vs. 3840×2160") | M4 |
| R-42 | Scopes for the active source's frame or the region: histogram (Y or R/G/B, linear or log), waveform (luma or RGB parade), vectorscope (Cb/Cr); an error histogram in the difference layout | M6 |
| R-43 | Difference modes: absolute (color, heat map), signed, squared and relative error | M6 |
| R-44 | Metric maps: per-pixel SSIM and FLIP of the shown frame pair in the difference layout | M6 |
| R-45 | Statistics of the active source's frame or region: mean, min, max, standard deviation per channel | M6 |
| R-46 | Loupe: a magnified inset around the cursor in every view | M7 |
| R-47 | Stacked (top/bottom) layout, swapping the two sources of split and difference, playback speed 1/8×–8× | M7 |
| R-48 | Frame size and bitrate graphs per source; keyframes and picture type under the timeline | M7 |
| R-49 | QP and motion-vector overlays where the decoder exports them | M7 |
| R-50 | The worst frames per source and metric, click to seek, in the export | M8 |
| R-51 | More metrics: VMAF models (default, NEG, 4K), CAMBI, XPSNR, ΔE (CIEDE2000 for SDR, ΔE ITP for HDR) | M8 |
| R-52 | Reference data for the new metrics from the pinned FFmpeg, compared per frame | M8 |
| R-53 | Headless metrics from the command line, results as CSV or JSON | M9 |
| R-54 | Image sequences (a directory or a numbered pattern) as video sources | M9 |
| R-55 | Reload a source when its file changes on disk | M9 |
| R-56 | Frame export per source: display PNG, coded samples (Y4M or 16-bit PNG), linear EXR; whole frame or region | M9 |

## Non-functional

| ID | Requirement |
|---|---|
| N-01 | 4× 4K 10-bit video in sync at ≥ 30 fps with hardware decode, on a mid-range discrete or recent integrated GPU |
| N-02 | UI stays responsive (≤ 16 ms frame) during decode and metrics |
| N-03 | *Removed (D-71):* shader node parameter latency |
| N-04 | Identical inputs give matching display on Linux and Windows (golden tests on the rendered image texture, not the egui frame): bit-identical for nearest-neighbour and integer-only paths; ≤ 1 LSB of the 8-bit display output for paths with transfer-function or tone-mapping math (D-30) |
| N-05 | Metric values match reference tools within tolerance: PSNR ±0.01 dB vs. FFmpeg psnr, SSIM ±0.001 vs. FFmpeg ssim, MS-SSIM ±0.001 vs. libvmaf float_ms_ssim, FLIP ±0.001 (mean) vs. NVIDIA's reference FLIP, VMAF ±0.1 vs. FFmpeg libvmaf |

## Milestones

Each milestone is shippable on its own. Acceptance criteria are the definition of done. [CI] and [HW] tags: see working rule 1.

### M0 — Skeleton

Workspace, crates, CI on Linux and Windows, eframe window with wgpu.
- [CI] CI green on both targets. A headless test creates a wgpu device on the software adapter (lavapipe / WARP), clears a texture to a color and reads it back.
- [HW] The window opens and clears to a color on Linux and on the Windows machine.
- [CI] Frame type (with opaque storage handles) exists with unit tests.
- [HW] Windows cross-build from Linux works: `cargo xtask win-test` builds the tests for `x86_64-pc-windows-msvc`, runs them on the Windows machine and reports results (see Testing and CI).
- [HW] `win-test` checks that a hardware D3D12 adapter is visible from the OpenSSH session and logs the adapter list. If only WARP is visible, record it in `docs/decisions.md` and switch [HW] Windows runs to a scheduled task in the logged-in session. (D-31)

### M1a — Decode and single-source viewer

R-02, R-03, R-11 (one source), R-13, R-36, R-37. (D-32)
- [CI] Load H.264, HEVC, AV1 in mp4/mkv and raw YUV / Y4M; play, pause, scrub, loop A–B.
- [CI] Frame step forward/back is exact on an H.264 clip with B-frames (seek test over every frame).
- [CI] Media and frame info for every clip in the test corpus match `ffprobe -show_streams -show_frames`, compared with software decode.
- [CI] Forced software fallback works.
- [HW] Hardware decode is used on Intel and NVIDIA when available, and logged.
- [CI] The FFmpeg loader logs version, configuration and path; a mismatched override is warned about (D-02).

### M1b — Multi-slot comparison

R-04 to R-10, R-11 (synced), R-12, R-40.
- [CI] Load 4 clips (H.264, HEVC, AV1 in mp4/mkv) and switch through all layouts and split/flip modes during playback.
- [CI] Two clips with different fps (24 and 30) stay aligned by timestamp while scrubbing.
- [CI] Zoom to 64× stays synced, also between a 1080p and a 4K clip.
- [CI] The inspector shows exact decoded values (8 and 10 bit), checked against FFmpeg's decoded frames.

### M2 — Still images

R-01.
- [CI] PNG, JPEG, TIFF, EXR and AVIF load at native bit depth; alpha is shown over a checkerboard.
- [CI] A still image works as a one-frame source, so it can be compared against a video frame.

### M3 — Color

R-14 to R-16, R-38.
- [CI] A PQ test clip tone-maps to SDR; 10-bit values in the inspector match FFmpeg's decoded output.
- [CI] Golden screenshot test passes on Linux and Windows within N-04 tolerances.
- [CI] On a 10-bit 4:2:0 PQ clip, every inspector field (raw planes, linear RGB, nits) matches a CPU reference; a pinned pixel stays put while stepping frames.

### M3a — Zero-copy on Linux

Intel/AMD: VAAPI → DMA-BUF → Vulkan import (or Vulkan Video, per the D-11 spike); NVIDIA: Vulkan Video decode on the wgpu device (see Architecture).
- [HW] 4× 4K 10-bit HEVC plays at ≥ 60 fps on an Intel iGPU and on an NVIDIA GPU with 0 bytes downloaded to the CPU (counted via tracing).
- [HW] Zero-copy and copy path give bit-identical frames on the test corpus.
- [CI] Missing extension or driver: falls back to the copy path, logged once.

### M3b — Zero-copy on Windows

D3D12VA on the wgpu device (all vendors); D3D11/QSV via shared handle.
- [HW] Same three criteria as M3a, run on the Windows test machine via `cargo xtask win-test`.

### M4 — Diff and metrics

R-17 to R-21, R-41.
- [CI] Metrics match reference tools within N-05 tolerances on the test corpus.
- [CI] Without `libvmaf` in the loaded FFmpeg, VMAF is hidden with a log line.
- [HW] Metrics for 1080p run at ≥ 30 fps on GPU.

### M5 — Export and sessions

R-22 to R-24.
- [CI] Save, close, reopen a session: identical view and metric values.

M6 to M9 add what comparable analysis tools offer (video-compare, YUView, tev, ICAT, MSU VQMT, Elecard); the numbers were free since D-71 (D-84).

### M6 — Scopes and error maps

R-42 to R-45.
- [CI] Scope kernels match their CPU reference on random frames; the new difference modes match the view shader's CPU reference.
- [CI] The means of the SSIM and FLIP maps equal the scalar metrics within 1e-5.
- [CI] Golden images for a heat map and a FLIP map.

### M7 — Viewing aids and codec view

R-46 to R-49.
- [CI] QP and motion vectors of an H.264 clip are consistent with its bitstream: one QP per macroblock in range, x264's I < P < B offsets, vector directions by picture type (D-89).
- [CI] Loupe and stacked-layout geometry, the bitrate window, and the playback clock at every speed are unit-tested.
- [HW] The QP and motion-vector overlays on a real H.264, VP9 or MPEG-2 clip look plausible.

### M8 — Metrics workflow

R-50 to R-52.
- [CI] VMAF (all models), CAMBI and XPSNR match the pinned FFmpeg per frame; CIEDE2000 matches the published test pairs; the ΔE kernel matches its CPU reference.

### M9 — Headless, sequences, export

R-53 to R-56.
- [CI] The command line runs the app's metrics job and matches FFmpeg's PSNR and XPSNR on the metric pairs.
- [CI] PNG and EXR sequences decode bit-exact; a changed file is detected once it is stable; exported coded samples equal FFmpeg's decode, and the display PNG the golden render.

## Testing and CI

- **Test corpus** in `testdata/`, generated by a script (`xtask gen-testdata`) using FFmpeg: gradients, color bars, a PQ clip, 24/30/60 fps clips, an H.264 clip with B-frames, 4:2:0/4:2:2/4:4:4 at 8 and 10 bit. Small files only; nothing large committed. Large perf clips (4× 4K) are generated on demand by `xtask gen-testdata --perf` and never committed.
- **FFmpeg for development:** `cargo xtask fetch-ffmpeg` downloads the pinned BtbN LGPL shared build into `.ffmpeg/` (git-ignored) and the build uses it through `FFMPEG_DIR`. A distro FFmpeg of the same major also works. (D-01)
- **Shader tests:** every WGSL kernel runs against its CPU reference on the corpus; max abs error asserted.
- **Metric tests:** compare against FFmpeg's psnr, ssim and libvmaf (incl. float_ms_ssim) filters and NVIDIA's reference FLIP on the same pairs (N-05).
- **Golden images:** render fixed views headlessly with wgpu, compare PNGs of the image texture (not the egui frame); tolerance 0 for nearest-neighbour and integer-only views, ≤ 1 LSB otherwise (N-04).
- **Seek tests:** for each clip, step through every frame forward and back and check the frame's PTS and hash.
- **CI:** `cargo xtask lint` (fmt, clippy with the strict workspace lints, rustdoc, the MSRV check, typos, TOML, cargo-shear, shellcheck, workflow lints; D-99), build and test on Linux and Windows, with coverage from Linux. GPU tests run on a software adapter (lavapipe / WARP) in CI, on real GPUs locally. `cargo deny` checks licenses.
- **Windows from a Linux dev machine:** cross-compile with cargo-xwin to `x86_64-pc-windows-msvc` (MSVC, not GNU, matching the native Windows CI). FFmpeg comes from the pinned prebuilt LGPL shared Windows build, pointed to by `FFMPEG_DIR`.
  - `cargo xtask win-test`: cargo nextest archive for the Windows target → copy archive, `testdata/` and FFmpeg DLLs over SSH (OpenSSH server on the Windows machine) → run `cargo-nextest run --archive-file` there with `--workspace-remap` → pull JUnit results back. Only cargo-nextest is installed on the Windows machine, no Rust toolchain. It also logs the visible D3D12 adapters (M0).
  - `cargo xtask win-deploy`: release build, zip of exe + DLLs + licenses, copied to the Windows machine.
  - Host and user come from `.cargo/xtask.toml` (not committed). The native Windows CI runner stays the source of truth for releases.
- **Dev environment:** a Nix flake devShell pins Rust, cargo-xwin, cargo-nextest, FFmpeg 8.x dev libs and Vulkan validation layers (optional, a plain distro setup must keep working, using `xtask fetch-ffmpeg` when the distro FFmpeg is a different major).
- **Benchmarks:** criterion for decode-to-display latency and metric throughput; tracked per milestone, not gated.

## License

NitPix is licensed under MIT, copyright Anton Kesy. Every dependency it ships with must be compatible with that.

- **FFmpeg:** bundle an LGPL build (no `--enable-gpl`), dynamically linked as shared libraries the user can replace. Never statically link FFmpeg.
- **Bring your own FFmpeg:** a setting or env var (`NITPIX_FFMPEG_DIR`) points NitPix at a user-supplied FFmpeg of the same major version, e.g. a GPL build with more decoders. On Linux this can simply be the system FFmpeg when its major matches. See "FFmpeg loading" for how the override is applied.
- **Other deps:** wgpu, egui (MIT/Apache-2.0), and libvmaf (inside the FFmpeg build). Check new deps with `cargo deny` in CI; allowed: MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0, BSD-2-Clause-Patent, plus OFL-1.1 and Ubuntu-font-1.0 for egui's bundled fonts (D-18).
- **Repo:** `LICENSE` at the root, `THIRD_PARTY_NOTICES.md` generated in release builds (cargo about), FFmpeg's LGPL text and source offer shipped with every release.
