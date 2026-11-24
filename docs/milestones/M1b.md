# M1b — Multi-slot comparison

R-04 to R-10, R-11 (synced), R-12, R-40.

Status: [CI] items pass locally (`cargo xtask ci` in the Nix devShell). As agreed, I didn't wait for GitHub CI or [HW] sign-off; the open [HW] items are listed below and in `M0.md` and `M1a.md`.

## Done

- **Slots and layouts (R-04, R-05, R-07):** up to four sources.
  - Layouts: single, side by side, 2×2 grid and split.
  - Drag a file onto a view to open it into that slot, or open from the path field into a chosen slot.
  - Keys 1–4 flip the active source in the single layout.
  - Each source shows a name badge; empty cells say where to drop (D-57).
- **Split view (R-06):** vertical, horizontal or diagonal, with any two slots as A and B; drag the divider to move it.
- **Synced zoom and pan (R-08, R-40):**
  - One zoom and center in reference pixels for all views, zooming around the cursor from 1/16× to 64×.
  - Nearest neighbour when magnified, an exact area filter when minified (D-07).
  - Sources of different size share the field of view through the width ratio, plus a manual scale and shift per source (D-55).
  - Drawn by NitPix's own view shader, not egui's dithering one (D-54).
- **Pixel grid (R-09):** 1-pixel lines from 8× of each source's own pixels.
- **Pixel inspector (R-10):**
  - For every source, at the hovered position mapped through its alignment: the pixel, every plane's raw value at native bit depth (P010 shifted down, floats as floats), which chroma sample is used, and the display RGB.
  - The hovered pixel is outlined in every view from 4×.
- **Timeline (R-11, R-12):**
  - The reference source drives stepping, the slider and A–B looping; the other sources follow by timestamp.
  - Each source has a frame offset, and playback presents every source's frames on one clock (D-56).
- **New test clips:** `sync_24fps.mp4` and `sync_30fps.mp4` (the same 2 s), `h264_420p8_640x360.mp4`, and raw dumps of decoded frame 5 for an 8-bit and a 10-bit clip.
- **Scripted checks:** `--layout`, `--zoom`, `--play`, `--cycle-layouts`, and per-slot playback statistics (D-58).

## Verified locally (Arch Linux, Intel Iris Xe)

- `cargo xtask ci` passes in the devShell: fmt, clippy `-D warnings`, build, tests on lavapipe in strict mode, cargo deny.
- [CI] **Four clips, all layouts and split kinds during playback:**
  - Loaded: H.264 24 fps, H.264 30 fps, HEVC 10-bit PQ, H.264 640×360.
  - Played with `--play --cycle-layouts`; every layout × split kind came up twice, with no errors, all four decoding on VAAPI.
  - The 30 fps source presented as many frames as the 24 fps reference per loop, because it ends at 2 s and holds its last frame until the 2.5 s reference loops. The 1 s sources presented proportionally fewer.
  - A screenshot of the grid showed each source on its correct frame for the timeline time.
  - This needs a display, so it runs locally only.
- [CI] **24 and 30 fps stay aligned while scrubbing:**
  - `r_12_24_and_30_fps_stay_aligned_while_scrubbing` scrubs 180 times, forwards and back, through both real clips. Each shown frame is the latest one started by the time, and is less than one frame old.
  - `SourceTiming` unit tests cover offsets and the clip ends.
- [CI] **Synced zoom to 64×, also between different sizes:**
  - `r_40_sources_of_different_size_show_the_same_content` and `r_08_zoom_is_nearest_with_grid_at_64x_and_per_source` test 1080p against 4K: the same screen point maps to exactly twice the coordinates in the 4K source.
  - The shader layers agree with that mapping.
  - Screenshot: a split view of 320×180 against 640×360 at 16× lines up exactly at a bar boundary, with grids at 16× and 8× of their own pixels.
- [CI] **Inspector values are FFmpeg's decoded values:**
  - `r_10_inspector_values_match_ffmpeg_decoded_frames` compares every plane's sample against FFmpeg's raw frame 5, at 8 and 10 bit.
  - Unit tests check which chroma sample is used, NV12/P010 interleaving and P010 shifting.
- **Shader checks:** the view shader matches its CPU reference within 1 code value on Intel and lavapipe, for magnified, 1×, 1/2.7×, 1/16×, grid and diagonal split. The single-pixel display reference used by the inspector is the same code the display-shader tests check.

## Not verified yet

- The inspector and divider dragging with a real pointer. Both are unit-tested in their parts, but nothing scripted moves the mouse.
- GitHub CI, Windows and NVIDIA: as for M1a.

## Deferred

- Gapless A–B looping across several sources; for now, all slots restart together at the wrap (D-56).
- Docking panels (`egui_dock`): the side panel and bars cover M1b's needs.
- Pinned pixels and the 5×5/9×9 neighbourhood (R-38, M3).

## [HW] checklist (maintainer sign-off)

- [ ] **Your own clips:** open four (e.g. 1080p and 4K HEVC 10-bit). Switch layouts, drag the split divider, zoom to 64× (the views stay aligned, and the grid shows at ≥ 8× of each source), and hover to read the inspector.
- [ ] **Timestamp sync:** a 24 fps and a 30 fps clip of the same content stay in sync while scrubbing and playing.
- [ ] **Windows:** the same checks after `cargo xtask win-deploy`.
