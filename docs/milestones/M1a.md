# M1a — Decode and single-source viewer

R-02, R-03, R-11 (one source), R-13, R-36, R-37.

Status: [CI] items pass locally (`cargo xtask ci` in the Nix devShell, Rust 1.100, lavapipe). GitHub CI hasn't run on this milestone yet. [HW] items: Intel/VAAPI done here; NVIDIA and Windows pending.

The M0 [HW] checklist is still open too; M1a was started on the maintainer's go-ahead.

## Done

- **FFmpeg 8.1.3, pinned (D-01, D-44):**
  - `cargo xtask fetch-ffmpeg` downloads BtbN's LGPL shared build (month-end tag), checks its SHA-256, and wires it into cargo through `.cargo/config.toml`.
  - For Windows it regenerates MSVC import libraries so the DLLs can be delay-loaded (D-47).
  - `xtask ci`, `win-test` and `win-deploy` fetch it as needed.
- **libclang check (D-43):** builds need libclang ≤ 21 for rsmpeg's bindgen. The devShell provides it; `xtask` fails early with a hint otherwise.
- **Test corpus (`testdata/`, 604 KB, committed):**
  - H.264/HEVC/AV1 in mp4/mkv, 8/10/12 bit, 4:2:0/4:2:2/4:4:4.
  - B-frames, an HDR10 clip with mastering display and MaxCLL, raw YUV and Y4M.
  - Expected `ffprobe` output and per-frame checksums from the pinned build. `cargo xtask gen-testdata` regenerates it all.
- **`nitpix-media`:**
  - `Source`: exact access to frame *n* in presentation order. It builds a packet index (D-19, D-51), decodes forward for nearby frames, seeks to the previous keyframe and retries further back if needed, and caches decoded frames (LRU, 512 MiB by default, D-20).
  - Decoding: VAAPI/NVDEC (Linux) and D3D12VA/D3D11VA/NVDEC (Windows), with automatic software fallback (D-53) and a forced-software option.
  - Media info (R-36) and per-frame info (R-37), including HDR metadata from the bitstream (D-45).
  - Raw video through FFmpeg's `rawvideo` demuxer (D-26).
  - `SourceWorker`: the source on its own thread, with a bounded event queue (8) and generation numbers so stale frames are dropped.
  - FFmpeg loader (D-02): logs version, libraries and path, refuses a major mismatch, warns when `NITPIX_FFMPEG_DIR` wasn't used. On Linux it re-executes with `LD_LIBRARY_PATH`; on Windows it uses `SetDllDirectoryW` plus delay-loading.
- **`nitpix-gpu`:** display conversion, a WGSL compute shader with a CPU reference (D-49). Every pixel format is tested against the reference within 1 code value. `DisplayConversion` records which matrix and range were used, and whether they were assumed (D-34).
- **`nitpix-app`:**
  - Single-source viewer: fit, cursor-anchored zoom from 1/16× to 64× (nearest-neighbour), drag to pan, Fit and 1:1 buttons.
  - Transport: play/pause, step ±1, first/last, scrub slider, A–B loop, with keyboard shortcuts Space, ←/→, Home/End.
  - Media and frame panels, raw-video dialog (D-50), software-decoding toggle, opening by path / drag and drop / command line.
  - `--play` and playback statistics for scripted checks (D-52).
  - Vulkan/DX12 only, with no OpenGL adapter, so the EGL shutdown errors are gone.
- **CI:** GitHub CI runs `cargo xtask ci`, caches the FFmpeg download, and installs libclang on Linux.

## Verified locally (Arch Linux, Intel Iris Xe)

- `cargo xtask ci` passes in the devShell: fmt, clippy `-D warnings`, build, all tests on lavapipe in strict mode, and cargo deny.
- [CI] All 10 clips decode bit-exactly: every frame's Adler-32 matches `ffmpeg -f framecrc` from the pinned build (`r_02_r_03_every_clip_decodes_bit_exact`).
- [CI] Frame stepping is exact on the H.264 B-frame clip: every frame backwards, then forwards, then jumps across GOPs, with a 1 MiB cache so stepping back really seeks (`r_11_frame_step_is_exact_in_both_directions`).
- [CI] Media info matches `ffprobe -show_streams` for every clip: codec, profile, level, size, SAR/DAR, pixel format, color tags, frame rates, time base, frame count, bit depth, container (`r_36_*`). HDR metadata matches frame 0's side data.
- [CI] Frame info matches `ffprobe -show_frames` for every frame of every clip: pts, pkt_dts, pict_type, key_frame, pkt_size, side data types (`r_37_frame_info_matches_ffprobe_frames`).
- [CI] Forced software decoding works; the corpus tests all run with it.
- [CI] The worker protocol is tested: show, play to end, A–B loop, stale generations, open failure (`tests/worker.rs`).
- [CI] FFmpeg loader report and override detection have unit tests. All three Linux override cases were checked by hand (see D-44).
- [HW] Intel: VAAPI is chosen automatically and gives identical pixels to software decoding (`NITPIX_EXPECT_HW_DECODE=1 cargo test -p nitpix-media --test corpus r_13`).
- The app was run on this machine:
  - HEVC 10-bit PQ opened through VAAPI in 61 ms.
  - Panels showed every R-36/R-37 field.
  - `--play` played the 24 fps clip at 24.0 fps with 0 frames skipped while looping.
  - The frame shown matched the burned-in frame counter.
- The Windows cross-build links. All seven FFmpeg DLLs are delay imports, checked with `llvm-readobj`.

## Not verified yet

- GitHub CI on this milestone, nothing pushed yet. On Windows, two things are new there: the `llvm-lib` step in `fetch-ffmpeg`, and bindgen against the runner's LLVM.
- The Windows app at runtime: `SetDllDirectoryW` with `ffmpeg\`, and D3D12VA/D3D11VA decoding.
- NVIDIA (NVDEC) decoding.

## Deferred

- Opening by file dialog (needs a new dependency, D-50).
- Showing the first frame before indexing finishes, for very large files (D-51).
- Multi-slot layouts, split/flip, synced zoom, pixel grid, inspector, frame-rate alignment, and the area filter below 1×: all M1b.
- Delay-loading is also untested with `cargo run` on Windows, where the DLLs come from `PATH` instead of `ffmpeg\`.

## [HW] checklist (maintainer sign-off)

- [ ] **NVIDIA (Linux):** `NITPIX_EXPECT_HW_DECODE=1 cargo test -p nitpix-media --test corpus r_13 -- --nocapture` prints `hardware decoder: NVDEC (CUDA)` and passes.
- [ ] **Windows:** `cargo xtask win-test` passes. Then, after `cargo xtask win-deploy`, run `%USERPROFILE%\nitpix\nitpix.exe --play --exit-after-frames 300 <clip>` from the desktop: the log shows FFmpeg loaded from `...\nitpix\ffmpeg\avcodec-62.dll`, hardware decoding (D3D12VA or D3D11VA), and playback statistics close to the clip's frame rate.
- [ ] **Intel (Linux):** done on the Iris Xe, see above.
- [ ] **By eye:** open a few of your own clips (4K HEVC 10-bit, AV1, H.264 with B-frames), then scrub, step and loop. Decoding should keep up and the UI should stay responsive (N-02).
