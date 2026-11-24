# M3a — Zero-copy on Linux

Status: Intel/AMD zero-copy works and passes the [CI] item locally (`cargo xtask ci` in the Nix devShell). On the Intel GPU it gives frames bit-identical to the copy path. The NVIDIA path is deferred (D-65), and 4×4K at 60 fps is not reached on the Intel iGPU (see below).

## Done

- **Spike (D-11 → D-64):** FFmpeg's Vulkan decoder doesn't run on ANV here (no `VK_KHR_video_decode_queue`), so Intel and AMD stay on VAAPI.
- **Export (`nitpix-media::ffmpeg::hw`):** VAAPI surfaces (NV12, P010) are mapped to DRM PRIME, and each plane is handed out as a DMA-BUF (`nitpix_core::hw::DmaBufFrame`). The mapping and the surface stay referenced until the importer is done.
- **Import (`nitpix-gpu::interop`):** each plane becomes an R8/RG8 or R16/RG16 texture through wgpu-hal's DMA-BUF import, then goes through the same `to_working.wgsl` as uploaded planes (D-66).
- **Frame lifetime (D-67):** the decode thread converts each frame, waits for the GPU, then releases the surface. The UI only holds converted textures.
- **Fallbacks:** each one is logged once, and that source switches to the copy path from the same frame. They cover:
  - no DMA-BUF import on the device;
  - no VAAPI;
  - an unsupported surface format;
  - multi-plane layers;
  - a failed import.
- **No libva:** automatic hardware decoding no longer aborts the process on Linux systems without libva; VAAPI is skipped (D-70).
- **Inspector:** a paused zero-copy frame is downloaded once, on demand, for raw values.
- **Counting:** `nitpix_media::downloaded_bytes()` counts every byte downloaded from hardware frames. It is shown in the System panel and logged at exit.
- **`--no-zero-copy`:** turns off zero-copy to compare the two paths on the same machine.
- **Performance, found while measuring 4×4K:**
  - Output textures are pooled instead of allocated per frame (D-68). That took a 4K conversion from about 45 ms to 4 ms.
  - Minified views no longer read the code-value texture unless a Y/U/V channel is shown (D-69).

## Verified locally (Intel Raptor Lake-P iGPU, Mesa ANV, iHD 26.2.4)

- [HW] **Bit-identical frames:** `nitpix-media/tests/zero_copy.rs` (run with `NITPIX_EXPECT_HW_DECODE=1`) decodes `h264_420p8_bframes.mp4` (60 frames, NV12) and `hevc_420p10_pq.mkv` (30 frames, P010) both ways. The linear-light and code-value textures are identical, and the zero-copy pass downloads 0 bytes.
- [CI] **Fallback:**
  - A zero-copy request without hardware decoding gives the same CPU frames as a plain open (`m3a_zero_copy_request_without_hw_decode_gives_cpu_frames`).
  - Without DMA-BUF import, the hardware test only checks that zero-copy degrades cleanly.
  - Pooled outputs are never reused while a frame is held (`m3a_pooled_outputs_are_not_reused_while_held`).
- **App:** four corpus clips in a grid play with "downloaded 0 bytes", against 20.7 MB with `--no-zero-copy`. A paused, pinned frame shows the same inspector values as the copy path (Y 659 on the PQ clip, 172 on the SDR clip), and downloads one frame per source (259 KB).
- **4×4K 10-bit HEVC (60 fps, generated with libx265; release build, 1440×900 window, grid layout):**

  | Path | Fit zoom | Downloaded |
  |---|---|---|
  | Zero-copy | 31 fps | 0 bytes |
  | Copy (`--no-zero-copy`) | 7.8 fps | 30.6 GB |

  At 1× zoom, zero-copy reaches 42 fps. One 4K stream alone converts in about 4 ms per frame.

## Not reached

- **60 fps for 4×4K on the Intel iGPU.** Hardware decoding and import are no longer the limit. What's left is memory bandwidth on the shared-memory iGPU:
  - The conversion writes two full-size `Rgba16Float` textures (D-62).
  - A minified view averages every source texel on every UI frame (D-07).

  Mip levels or a lower-precision working texture would trade away exactness, so neither is done without a decision. A discrete GPU, or the NVIDIA criterion, is the real test.

## Deferred

- **NVIDIA zero-copy:** Vulkan Video on a device NitPix creates (D-08, D-65).
- **Vulkan Video on Intel and AMD:** once ANV exposes video decode by default (D-64).

## [HW] checklist

- [ ] **NVIDIA (Linux):** implement D-08; 4×4K 10-bit HEVC at ≥ 60 fps with 0 bytes downloaded; bit-identical to the copy path.
- [ ] **AMD (RADV + VAAPI):** `NITPIX_EXPECT_HW_DECODE=1 cargo test -p nitpix-media --test zero_copy` passes.
- [ ] **Intel, 4×4K at ≥ 60 fps:** not met on the Raptor Lake-P iGPU (31 fps); recheck on a faster Intel GPU (e.g. Arc).
- [ ] **A VAAPI driver that exports compressed (CCS) surfaces:** falls back to the copy path with one warning.
