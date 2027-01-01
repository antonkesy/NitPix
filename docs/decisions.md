# Decisions

Each entry records a choice made where [spec.md](spec.md) was ambiguous, contradictory or incomplete (working rule 8). IDs are stable; later entries may supersede earlier ones but never reuse their number.

**Status:**
- **Accepted:** came out of the Nov 24, 2026 spec review and was applied by the maintainer.
- **Default:** the simplest reading, chosen while applying the review. Change it here if you disagree.
- **Superseded:** replaced by the later entry named in it; kept for the history.

## Toolchain and dependencies

### D-01 · Pin FFmpeg 8.x, one build everywhere · Accepted
- **Context:** The spec named FFmpeg 7.x. rsmpeg's latest release (`0.18.0+ffmpeg.8.0`) targets 8.0, and the dev machine's distro ships 9.0.2. rsmpeg binds one FFmpeg major at build time, and each major has its own library names and ABI.
- **Decision:** Use FFmpeg 8.x through rsmpeg's `ffmpeg8` feature. Use one pinned BtbN LGPL shared build (Linux and Windows) for CI, releases and `win-test`. `cargo xtask fetch-ffmpeg` puts the same build in `.ffmpeg/` for development, so a distro FFmpeg of another major (like Arch's 9.x) doesn't block a plain setup.
- **Verify in M1:** the pinned build includes libvmaf, libplacebo, zimg, libvpl, SVT-AV1, VAAPI, nvcodec headers and AMF.

### D-02 · How "bring your own FFmpeg" works · Accepted
- **Context:** FFmpeg is linked when the binary loads, so a setting read later can't change which libraries are used.
- **Decision:**
  - A user-supplied FFmpeg must be the same major version as the build.
  - **Linux:** bundled libs live in `lib/` (runpath `$ORIGIN/lib`). If `NITPIX_FFMPEG_DIR` or the settings-file equivalent is set, NitPix re-executes itself once with `LD_LIBRARY_PATH` set to that directory.
  - **Windows:** FFmpeg DLLs are delay-loaded and kept in an `ffmpeg\` subfolder, never next to the exe. `SetDllDirectoryW` selects the override directory or the bundled one before the first FFmpeg call.
  - **Both:** at startup NitPix logs the loaded version, configuration and library path, refuses a major mismatch with a clear error, and warns when an override was set but the bundled libs were loaded anyway (e.g. different library names).
- **Risk:** delay-load supports only function imports. Check in M1 that rsmpeg pulls in no FFmpeg data symbols.

### D-15 · Where `unsafe` is allowed · Accepted (nitpix-ffi part superseded by D-71)
- **Update (D-71):** `nitpix-ffi` is gone; only `nitpix-gpu::interop` and `nitpix-media::ffmpeg` may use `unsafe`.
- **Context:** HW frame mapping, `AVD3D12VADeviceContext` setup, AVFrame lifetimes and plane access go through raw `rsmpeg::ffi` calls. Those live in `nitpix-media`, which the old rule didn't cover. `nitpix-ffi` is the plugin ABI crate, not a home for FFmpeg code.
- **Decision:** `unsafe` is allowed in `nitpix-ffi`, `nitpix-gpu::interop` and `nitpix-media::ffmpeg`. Each exposes a safe API. All other crates use `#![forbid(unsafe_code)]`.

### D-16 · VMAF through FFmpeg's `libvmaf` filter · Accepted
- **Context:** The spec planned a separate libvmaf FFI binding in `nitpix-metrics`. The pinned FFmpeg build already contains libvmaf, and M7 was going to build libavfilter graph support anyway (M7 is gone since D-71; the wrapper now serves VMAF only).
- **Decision:** Run VMAF (and the `float_ms_ssim` reference in tests) through libavfilter, using `nitpix-media`'s filter wrapper. There's no libvmaf FFI. If the loaded FFmpeg lacks `libvmaf`, the metric is hidden with a log line.

### D-17 · Pre-approved dependencies · Accepted (`libloading` superseded by D-71)
- **Update (D-71):** `libloading` was only for plugins and is no longer pre-approved.
- **Update (D-99):** the code-quality tools (cargo-shear, cargo-llvm-cov, typos, taplo, shellcheck, actionlint, zizmor, nixfmt, statix, deadnix) are pre-approved too.
- **Context:** The architecture already relies on crates the stack table didn't list, so rule 7 would have stopped work for an approval each time.
- **Decision:** Pre-approved: `ash`, `windows`, `bytemuck`, `criterion` (dev), `toml` (xtask), `libloading` (M9), and the tools `cargo-deny` and `cargo-about`. Anything else still needs asking.

### D-18 · ONNX Runtime packaging and the license allowlist · Accepted (ONNX part superseded by D-71)
- **Update (D-71):** there is no ONNX Runtime and no ort. The license allowlist below still applies.
- **Context:**
  - ort's CUDA and TensorRT backends rely on NVIDIA libraries under proprietary licenses, and the DirectML redistributable is under a Microsoft license.
  - ort's default build downloads ONNX Runtime binaries during the build, which the Nix sandbox blocks.
  - egui's bundled fonts are `OFL-1.1 AND Ubuntu-font-1.0`, and "Unicode" in the spec really means `Unicode-3.0`.
- **Decision:**
  - Use ort with `load-dynamic`. Releases bundle only the ONNX Runtime CPU build (MIT). Other backends load from an ONNX Runtime the user supplies (`ORT_DYLIB_PATH`).
  - The `cargo deny` allowlist adds `OFL-1.1`, `Ubuntu-font-1.0` and `Unicode-3.0`, and spells out `BSD-2-Clause` and `BSD-3-Clause`.

### D-26 · Raw YUV and Y4M through FFmpeg · Default
- **Context:** The spec planned an own raw YUV reader. FFmpeg's `rawvideo` demuxer takes `video_size`, `pixel_format` and `framerate` as options, and `yuv4mpegpipe` reads Y4M.
- **Decision:** Use those demuxers, with no own reader. This means less code, every FFmpeg pixel format supported, and one decode path for everything.

### D-28 · JSON only for sessions and export · Default
- **Context:** The stack listed both serde_json and ron.
- **Decision:** Use serde_json for sessions and metric export. RON is dropped, one crate fewer.

### D-29 · Linux glibc baseline · Default
- **Context:** A binary built on `ubuntu-latest` needs that runner's glibc version or newer.
- **Decision:** Build Linux releases on the oldest supported Ubuntu runner (currently ubuntu-22.04, glibc 2.35) and state the baseline in the release notes.

## Frame model and graph

### D-03 · Native format through the graph; explicit convert nodes · Accepted (graph part superseded by D-71)
- **Update (D-71):** there is no graph. Frames keep their native format from decoder to display and metrics, and every conversion stays an explicit, named step.
- **Context:**
  - The spec made linear-light Rgba16Float in BT.2020 the working format and had metrics read graph outputs.
  - FFmpeg's psnr, ssim and libvmaf measure the coded YUV integer values. Converting 10/12-bit YUV (especially PQ) to f16 linear and back is not lossless.
  - So the N-05 tolerances couldn't be met, and a pass-through node would have changed pixels.
- **Decision:**
  - Frames keep their native format through the graph.
  - Nodes declare an input requirement. When it differs from what they receive, the graph inserts an explicit `convert` node, which is visible in the pipeline list and in R-39 info.
  - Metrics read the native format.

### D-04 · Which representation each metric uses · Default
- **Decision:**
  - PSNR-Y, SSIM, MS-SSIM and VMAF run on the YUV planes at native bit depth.
  - PSNR-RGB and FLIP run on RGB, after an explicit YUV→RGB step for YUV sources.
  - For HDR, PSNR and SSIM run on code values, as FFmpeg does. FLIP uses LDR-FLIP for SDR transfers and HDR-FLIP for PQ and HLG.
- **Why:** this matches what the reference tools in N-05 measure.

### D-05 · Opaque GPU and HW storage in `nitpix-core` · Default
- **Context:** `nitpix-core` is meant to have no GPU and no FFmpeg dependency, yet `Frame` holds `Gpu(texture)` and `HwSurface(handle)`.
- **Decision:** `GpuHandle` and `HwHandle` wrap `Arc<dyn Any + Send + Sync>`. `nitpix-gpu` and `nitpix-media` downcast them to their own types, so core stays free of wgpu and FFmpeg.
- **Why this over making core depend on wgpu:** core can be tested on its own (the plugin ABI that was the other reason is gone, D-71).

### D-06 · Sequential nodes, plus Node trait changes · Superseded by D-71
- **Context:** `process(&Frame) -> Frame` gives one output per input, immediately. Encoders hold frames back (B-frames, lookahead), and each encoded frame depends on all earlier ones. Some FFmpeg filters and video models also keep state across frames.
- **Decision:**
  - Add `NodeKind::{Stateless, Sequential}`. Sequential nodes use `send(Option<&Frame>)`, `receive()` and `reset()`.
  - Sequential nodes run front to back over the active range (loop A–B, else the whole clip) on a worker, starting at the range start. Seeking doesn't restart them, and finished frames are cached.
  - A frame not produced yet shows the newest finished frame with the "processing" badge. Its metrics are pending, never computed from unprocessed input.
  - A parameter change resets the node and restarts it from the range start.
  - Other trait changes:
    - `set_param` returns `Result`, so R-30 can validate a filtergraph;
    - `output_info` returns `Result`;
    - `id()` returns `&str`, not `&'static str` (plugins can be unloaded);
    - nodes declare `input_requirement()` (D-03).

### D-19 · Background frame index per source · Accepted
- **Context:** Several requirements need to know every packet in the file up front: exact frame stepping, VFR handling, the R-36 frame count (mkv often has no `nb_frames`) and R-37 packet size and keyframe flag.
- **Decision:** One full demux pass per source on a background thread records PTS, DTS, keyframe flag and packet size. Picture type comes from decoded frames.

### D-20 · Backward frame cache · Default
- **Context:** Stepping back in a long-GOP HEVC clip means decoding from the previous keyframe every time. The 8-frame forward queue doesn't help.
- **Decision:** Keep a per-source cache of recently decoded frames, bounded by a memory budget (default: one GOP), separate from the forward queue.

### D-21 · Texture upload off the UI thread · Accepted
- **Context:** With the copy path, 4× 4K 10-bit at 30 fps uploads about 3 GB/s. That breaks the 2 ms rule if done on the UI thread.
- **Decision:** Upload from a worker using wgpu's `Queue`, which can be used from any thread. The UI thread only draws.

## View and display

### D-07 · R-40 reading, and the filter below 1× · Accepted (R-40) / Default (filter)
- **Context:** "Never resampled for display" contradicted a split slider between a 1080p and a 4K clip. That only works if both show the same field of view, which means one gets scaled.
- **Decision:**
  - **R-40:** sources are never pre-scaled to a common size. Each view samples its own source's pixel grid directly in one pass, with the size ratio built into the sampling transform, so every view shows the same field of view. The per-source scale override can show a source at its own 1:1.
  - **R-08:** below 1× zoom, use an area filter (exact average of the source pixels each display pixel covers), with no mipmap blending.

### D-27 · No HDR display output for now · Default
- **Decision:** HDR sources are always tone-mapped to an SDR display (R-15). HDR swapchain output is a non-goal for now. Revisit when egui/wgpu HDR surfaces are usable on both platforms.

### D-33 · R-14 channel names · Default
- **Context:** "Y" and "luma-only" looked like duplicates.
- **Decision:** Y, U and V are the source's own planes. "Computed luma" is luma calculated from display RGB, so it also works for RGB sources.

### D-34 · Display RGB before M3 · Default
- **Context:** R-10 (M1b) shows display RGB, but color tags and overrides only arrive in M3.
- **Decision:** In M1 and M2, display RGB uses the file's tags when present, else BT.709 limited range. The inspector shows which was used. This conversion is an explicit, named step (rule 6).

### D-14 · Frame pairing when frame rates differ · Default
- **Context:** R-12 says sources are aligned by timestamp, but not which frames the metrics compare when frame rates differ.
- **Decision:** At time *t*, each source shows its frame with the largest PTS ≤ *t* after offset. Metrics compare the frames shown at each reference frame's time.

## Hardware interop

### D-08 · NVIDIA on Linux: NitPix creates the VkDevice · Accepted
- **Context:** FFmpeg's Vulkan decoder needs device extensions, features and a video-decode queue family that wgpu doesn't enable by default. FFmpeg also submits work to the same queues.
- **Decision:**
  - NitPix creates the device through ash with those extensions, features and the decode queue family, then hands it to wgpu via `Adapter::create_device_from_hal`.
  - The same device goes to FFmpeg as an `AVVulkanDeviceContext`. Shared queues are synchronized through FFmpeg's `lock_queue` / `unlock_queue` callbacks.
- **Prototype first in M3a.**

### D-09 · Two-plane formats (NV12 / P010) · Default
- **Decision:** If wgpu supports NV12 / P010 textures on the backend, use them. Otherwise import each plane as its own R8/RG8 (R16/RG16) image. Check wgpu 30's P010 support on Vulkan and DX12 at the start of M3a.

### D-10 · DRM modifiers · Default
- **Context:** Intel drivers may hand out compressed surfaces whose modifier adds an extra aux plane.
- **Decision:** Request modifiers without an aux/CCS plane. If only compressed ones are offered, use the copy path and log it.

### D-11 · Vulkan Video on Intel and AMD: spike in M3a · Default
- **Context:** Mesa's Intel and AMD drivers (ANV, RADV) also support Vulkan Video. One Vulkan path for all vendors would replace VAAPI + DMA-BUF.
- **Decision:** M3a starts with a short spike comparing the two paths on Intel. Record the result here as a new entry. VAAPI stays the plan unless the spike shows Vulkan Video is good enough.

### D-13 · Waiting on FFmpeg's D3D12 fence · Accepted
- **Context:** wgpu has no public API to wait on an external fence.
- **Decision:** Call `ID3D12CommandQueue::Wait` on FFmpeg's decode fence through `as_hal`, before the wgpu submit that reads the frame.

## Metrics

### D-22 · SSIM variant · Accepted
- **Decision:** Implement FFmpeg's SSIM: x264-style 8×8 blocks with a 4-pixel step, not the 11×11 Gaussian window. That is what N-05 compares against.

### D-23 · References for MS-SSIM and FLIP · Accepted
- **Context:** FFmpeg has no MS-SSIM or FLIP filter to compare against.
- **Decision:**
  - MS-SSIM: compare with libvmaf's `float_ms_ssim`, tolerance ±0.001.
  - FLIP: compare with NVIDIA's reference implementation (BSD-3-Clause, tests only), tolerance ±0.001 on the mean. Both are added to N-05.

### D-24 · Average PSNR · Accepted
- **Decision:** Average PSNR over frames comes from the mean MSE, as FFmpeg's psnr filter computes it. Min and max are per frame.

### D-25 · PSNR of identical frames · Default
- **Decision:** MSE 0 gives +∞. The UI shows "∞", CSV writes `inf`, JSON writes the string `"inf"`, since JSON has no infinity.

## Testing and process

### D-12 · [CI] / [HW] criteria and sign-off · Accepted
- **Context:** Some acceptance criteria need real hardware or the Windows machine. Under the strict "every criterion passes" rule, an agent could never finish M1.
- **Decision:**
  - Criteria are tagged [CI] or [HW].
  - When every [CI] criterion passes, the agent writes a [HW] checklist with exact commands into `docs/milestones/Mn.md` and stops.
  - The next milestone starts after the maintainer signs those items off in that file.

### D-30 · N-04 tolerance · Accepted
- **Context:** Vulkan and DX12 drivers, including lavapipe and WARP, don't promise identical results for `pow`/`exp` in the PQ and tone-mapping math.
- **Decision:**
  - Bit-identical for nearest-neighbour and integer-only paths.
  - ≤ 1 LSB of the 8-bit display output for paths with transfer-function or tone-mapping math.
  - Golden tests compare the image texture, not the egui frame.

### D-31 · GPU visibility in the `win-test` SSH session · Accepted
- **Context:** OpenSSH on Windows runs commands in a non-interactive service session, where a hardware D3D12 adapter may not be visible.
- **Decision:** In M0, `win-test` logs the D3D12 adapters it can see.
  - Hardware adapter visible: SSH runs stay the plan.
  - Only WARP visible: record it here, and run [HW] Windows tests through a scheduled task in the logged-in session instead.

### D-32 · Split M1 into M1a and M1b · Accepted
- **Context:** M1 bundled 14 requirements.
- **Decision:**
  - **M1a:** decode, index, seek, single-source playback, info panels (R-02, R-03, R-11, R-13, R-36, R-37).
  - **M1b:** slots, layouts, sync, inspector (R-04 to R-12, R-40).
  - v0.1 still ships after M4, so the split doesn't affect versioning.

## M0

### D-35 · `tracing-subscriber` for log output · Accepted
- **Context:** `tracing` needs a subscriber to print anything, and the stack didn't list one.
- **Decision:** Use `tracing-subscriber` (with `env-filter`, so `RUST_LOG` works) in `nitpix-app` and future binaries only. Libraries emit through `tracing` and never install a subscriber.

### D-36 · The pipeline owns parameter values · Superseded by D-71
- **Context:** The Node trait sets parameters but has no getter, yet cache keys (hash of every parameter up to a node) and sessions (R-23) need the current values.
- **Decision:** `Pipeline` validates each value against the node's `ParamSpec`, passes it to `Node::set_param`, and stores it only if the node accepts it. The stored values are hashed into the cache key and will be what sessions save. Nodes don't expose a getter.

### D-37 · `NodeCtx` carries services as `dyn Any` · Superseded by D-71
- **Context:** GPU nodes need the wgpu device, but `nitpix-core` has no GPU types (D-05).
- **Decision:** `NodeCtx` holds an optional `&(dyn Any + Send + Sync)`. `nitpix-gpu` will pass its context there, and GPU nodes downcast it with `ctx.services::<T>()`.

### D-38 · CPU plane layout · Default
- **Context:** `FrameStorage::Cpu` needs one fixed memory layout per pixel format.
- **Decision:** Match FFmpeg's little-endian formats, so decoded planes need no repacking:
  - samples wider than 8 bits are little-endian `u16`;
  - planar 10/12-bit YUV and gray are LSB-aligned (`yuv420p10le`);
  - `P010` is MSB-aligned;
  - subsampled plane sizes round up for odd frame sizes.
- A frame's buffer may omit the padding after its last row. `Frame::new` checks plane count, strides and buffer lengths.

### D-39 · Software adapter in tests · Default
- **Decision:** GPU tests ask for the software adapter (lavapipe / WARP).
  - `NITPIX_REQUIRE_SOFTWARE_ADAPTER=1` (set in CI) makes a missing software adapter a failure.
  - Without it, tests fall back to the default adapter so they still run on machines without lavapipe.
  - `NITPIX_EXPECT_HW_ADAPTER=1` (set by `win-test`) asserts that a hardware adapter is visible (D-31).

### D-40 · Nix devShell on non-NixOS hosts · Default
- **Context:** Binaries built in the devShell use Nix's glibc and Vulkan loader, which can't load the host's GPU drivers (checked on Arch: no adapters found).
- **Decision:** The devShell always adds Nix's lavapipe, so GPU tests run (on the same software adapter as CI). On non-NixOS hosts it prints a note: to run the app on the real GPU, use the plain distro setup or nixGL. The devShell pins the latest stable Rust; `rust-toolchain.toml` asks rustup for `stable` with clippy and rustfmt.

### D-41 · Formatting · Default
- **Decision:** `rustfmt.toml` sets `max_width = 120` with `use_small_heuristics = "Max"`. CI runs `cargo fmt --check` on Linux.

### D-42 · Scripted window check · Default
- **Decision:** `nitpix --exit-after-frames <n>` draws `n` frames, closes the window and exits with status 0. The [HW] window checks use it, so "the window opens" has a pass/fail result.

## M1a

### D-43 · libclang 21 or older for FFmpeg bindings · Accepted
- **Context:** rsmpeg 0.18 requires rusty_ffmpeg 0.16.x, which generates its bindings with bindgen 0.71. With libclang 22 (Arch's current LLVM), bindgen 0.71 turns about 15 structs, `AVFormatContext` among them, into opaque placeholders, and rsmpeg then fails to compile. bindgen 0.73 fixes this (tested), but rsmpeg can't use it yet. CI runners ship older LLVM versions and are unaffected.
- **Decision:** Builds need libclang 21 or older, selected through `LIBCLANG_PATH`. The Nix devShell sets it to nixpkgs' libclang 21. On Arch: `pacman -S clang21` and `LIBCLANG_PATH=/usr/lib/llvm21/lib`. `cargo xtask ci`, `win-test` and `win-deploy` check for libclang 22+ first and fail with that hint.
  - **GitHub:** the workflows use `.github/actions/install-libclang`, a shell-only composite action. It takes libclang and clang's builtin headers out of the LLVM 21.1.8 release, checks the archive's SHA-256, and passes the directory to the build steps as `LIBCLANG_PATH`. It replaced KyleMayes/install-llvm-action, which still ran on the deprecated Node.js 20.
- **Revisit:** when rsmpeg moves to a rusty_ffmpeg with bindgen ≥ 0.73.

### D-44 · The pinned FFmpeg build in practice · Default
- **Pin:** BtbN `autobuild-2026-10-31-12-59`, FFmpeg n8.1.3, LGPL shared, Linux x64 and Windows x64, with SHA-256 sums in `xtask/src/ffmpeg.rs`. Month-end autobuilds are kept long-term; dailies disappear after about two weeks. rsmpeg 0.18 targets the 8.0 API, and its bindings are generated from the 8.1 headers at build time; 8.1 keeps the 8.0 ABI (same library majors).
- **Contents (checked):** libvmaf, libplacebo, zimg, libvpl, SVT-AV1, libaom, dav1d, VAAPI, Vulkan, CUDA/NVDEC/NVENC and AMF are in. `dnn_processing` is not. x264 and x265 are not (LGPL build).
- **Layout:** `cargo xtask fetch-ffmpeg` puts the host build in `.ffmpeg/host` (`--target windows` puts it in `.ffmpeg/win64` for cross builds). `.cargo/config.toml` sets `FFMPEG_DLL_PATH` and `FFMPEG_INCLUDE_DIR` to it, so a plain `cargo build` works. rusty_ffmpeg is always used in that `FFMPEG_DLL_PATH` mode, because its other modes pick the link method from the build host's OS, which breaks cross builds.
- **Finding the libraries at runtime (Linux):**
  - `DT_RUNPATH` only covers a binary's direct dependencies, and the linker drops FFmpeg libraries a binary doesn't call (e.g. libswresample, which only libavcodec uses).
  - Test binaries use `DT_RPATH` (`--disable-new-dtags`), which also covers indirect dependencies.
  - The app uses `DT_RUNPATH` (`$ORIGIN/lib` plus the build's lib dir), because only `DT_RUNPATH` lets `LD_LIBRARY_PATH` win for the D-02 override. It queries every FFmpeg library's version at startup, so all seven are direct dependencies. Checked: the bundled build loads by default, an FFmpeg 9 override is ignored with a warning, and a matching override is used.
- **Finding the libraries at runtime (Windows):** tests find the DLLs through `PATH` (`xtask ci` and `win-test` set it); the app delay-loads them (D-47).

### D-45 · Stream tags vs. frame tags · Default
- **Context:** Containers often leave color tags and HDR metadata unset while the bitstream carries them in every frame. In the HEVC PQ test clip, FFmpeg 8.1 reports no primaries or transfer at stream level, and the mastering display and MaxCLL appear only as frame side data.
- **Decision:**
  - `VideoInfo.color` holds the stream-level tags exactly as ffprobe `-show_streams` reports them, and is tested against it.
  - `VideoInfo.frame_color` holds the first frame's tags. HDR metadata falls back to the first frame's side data.
  - The media panel shows the stream value and, where that is unset, the frame value marked "(from first frame)".
  - Display conversion always uses each frame's own tags.

### D-46 · One GPU context per test process · Default
- **Context:** On Arch's Vulkan loader, creating a wgpu instance on one thread while another thread destroys one segfaults inside `vkEnumerateInstanceExtensionProperties` (a null function pointer in libvulkan). Parallel GPU tests hit it reliably on the Intel GPU. It is not a NitPix bug, since `nitpix-gpu` has no `unsafe`, and the app only ever has one instance.
- **Decision:** GPU test files share one `GpuContext` per process through a `OnceLock`. That avoids the race and is faster.

### D-47 · Windows delay-load needs MSVC short import libraries · Default
- **Context:** BtbN's `.lib` files are MinGW-style long import libraries (dlltool stub objects). `lld-link` and `link.exe` link those as ordinary objects, so `/DELAYLOAD` silently has no effect and the DLLs stay regular imports. BtbN also ships `.def` files, but without a `LIBRARY` line.
- **Decision:** `xtask fetch-ffmpeg` regenerates `lib/<name>.lib` for the Windows build from each `.def` with `llvm-lib`, adding `LIBRARY <name>-<major>.dll`. The exports contain no data symbols, so delay-loading is allowed. This needs `llvm-lib` (in the Nix devShell; part of LLVM on Windows). Checked with `llvm-readobj --coff-imports`: all seven FFmpeg DLLs are delay imports.

### D-48 · Ignored advisory: `paste` is unmaintained · Default
- **Context:** `cargo deny` reports RUSTSEC-2024-0436: `paste` is unmaintained. It is a compile-time proc macro used by rsmpeg, so none of it ships, and the advisory is not a vulnerability.
- **Decision:** Ignore this one advisory in `deny.toml`, with the reason recorded there. Remove the ignore when rsmpeg drops `paste`.

### D-49 · Display conversion until M3 · Default
- **Decision:**
  - Each frame is converted to RGBA8 by a WGSL compute shader on the decode thread (D-21), from integer textures holding the exact code values.
  - Chroma is taken from the co-sited sample (`x >> shift`), with no chroma filtering, so what is drawn is what the inspector will report.
  - No transfer function and no tone mapping yet: code values only go through the YUV matrix, so PQ/HLG content looks flat until M3.
  - Float RGB is clamped to [0, 1]. RGB24/RGB48 are repacked to RGBA at upload, since GPUs have no 3-component formats; that is a layout change, not a color conversion.
  - The CPU reference (`display/reference.rs`) matches the shaders within 1 code value for every pixel format, on lavapipe and on Intel.

### D-50 · Opening files in M1a · Default
- **Decision:** Files open from the command line, a path field or drag and drop. Drag and drop (R-04) is already in for the single slot because egui provides it for free. A native file dialog would need a new crate (e.g. `rfd`), so it waits until asked for.
- Raw video (`.yuv`, `.raw`, …) opens a dialog for size, pixel format and frame rate, pre-filled from the file name (e.g. `clip_1920x1080_yuv420p10le_25.yuv`). It shows how many frames the file holds at those settings; a fractional count means the settings are wrong.

### D-51 · The frame index is built when the file opens · Default
- **Context:** D-19 asks for a background index pass. Indexing reads every packet, so for a large file it is I/O-bound and can take seconds.
- **Decision:** In M1a, the index is built on the source's decode thread while the file opens, so the UI never waits (rule 5), but the first frame appears only after indexing. Showing the first frame early and indexing progressively is deferred until large-file opening times matter (N-01 work, M3a).

### D-52 · Playback timing · Default
- **Decision:**
  - Frames are shown when their PTS, measured from the first frame of the playback, comes due on the wall clock.
  - If several frames are due at once, the newest is shown and the others are skipped (counted in `--play` statistics).
  - When an A–B loop wraps, the clock restarts one frame duration after the last frame was due.
  - The UI holds at most 3 decoded frames, and the decode thread's queue holds 8 more.
  - Checked on the 24 fps clip: 24.0 fps, nothing skipped.

### D-53 · Hardware decoding order · Default
- **Decision:** Linux tries VAAPI, then NVDEC (CUDA). Windows tries D3D12VA, then D3D11VA, then NVDEC.
  - QSV isn't tried, because D3D11VA/D3D12VA cover Intel on Windows.
  - Vulkan Video isn't used for decoding yet (zero-copy work, M3a).
  - If a hardware decoder produces a pixel format NitPix has no layout for (e.g. Y210 for 4:2:2 10-bit), the source reopens in software and logs it.

## M1b

### D-54 · Images are drawn with NitPix's own view shader · Default
- **Context:** egui's image shader dithers its output (up to half a code value of noise), which breaks pixel-exact display (N-04). The area filter below 1× (D-07), the pixel grid and split clipping need a shader anyway.
- **Decision:** Every view draws its sources through `shaders/view.wgsl` from an egui paint callback.
  - Nearest neighbour when magnified; below 1×, the exact area-weighted average of the covered source pixels; 1-pixel grid lines from 8× of each source's own pixels; half-plane clipping for split views.
  - Values are written unchanged to egui's non-sRGB framebuffer, and linearized only if the framebuffer is sRGB.
  - Its CPU reference matches within 1 code value on Intel and lavapipe.

### D-55 · Shared view and different sizes (R-40) · Default
- **Decision:**
  - Zoom and pan live in the reference slot's pixel coordinates and are shared by all views.
  - Each source maps onto the reference by the **width** ratio of the two sizes, which keeps its pixel aspect, times a manual scale, plus a manual shift in reference pixels.
  - "Fit" fits the reference into one view; zoom is clamped to 1/16×–64× of the reference.
  - The grid appears per source when that source is at ≥ 8× of its own pixels, so a 4K source next to a 1080p reference shows its grid at 16× reference zoom.

### D-56 · One timeline, driven by the reference · Default
- **Decision:**
  - Time is seconds from each source's first frame (D-14); the reference slot's frames drive stepping, the slider and the end of the timeline.
  - The per-source frame offset converts to time with the source's nominal frame duration. A source shows its first frame before it starts and holds its last frame after it ends.
  - Playback runs every slot's decode thread from its frame at the start time and presents each frame when the shared clock reaches its time.
  - At an A–B loop wrap all slots restart together, which can cause a short hitch at the loop point; a gapless loop needs read-ahead across the wrap and can come later.

### D-57 · Opening into slots (R-04) · Default
- **Decision:**
  - Dropping a file on a view opens it into that view's slot. In a split view, each side is its own drop target; an empty cell adds a new slot. With four slots, a drop replaces the active one.
  - The path field opens into a chosen slot or a new one; the command line takes up to four files.
  - The layout grows with the sources (1: single, 2: side by side, 3–4: grid) unless the user picked split or `--layout` was given.
  - Keys 1–4 select the active source, which is what the single layout shows (flip, R-07).

### D-58 · Scripted UI checks · Default
- **Decision:** `--layout`, `--zoom`, `--play` and `--cycle-layouts` (switches layout, split kind and active slot every 40 frames) let the UI acceptance checks run without a pointer. With `--exit-after-frames`, each slot logs its decoder and the frames presented.

## M2

### D-59 · How still images are read · Default
- **Decision:**
  - PNG, TIFF and EXR are read with the `image` crate (in the stack; only its `png`, `tiff` and `exr` features).
  - JPEG, AVIF and every other format go through FFmpeg, as one-frame sources. That way JPEG's YCbCr samples stay as coded (full-range 4:2:0) instead of being converted to RGB by an image decoder (rule 6).
  - Bit depth is kept. 16-bit becomes little-endian `u16`; EXR stays `f32`.
  - Gray+alpha has no NitPix layout and becomes RGBA with the gray value copied into R, G and B; RGB float gets an opaque alpha. Both are layout changes only.
  - Tags: images read with the `image` crate are full range, RGB, and linear for EXR; nothing else is read yet (ICC profiles and PNG `cICP` come with color in M3).
  - Checked: every test image matches the pinned FFmpeg's decode of the same file byte for byte (float for EXR).

### D-60 · Alpha over a checkerboard · Default
- **Decision:** The view shader composites pixels with alpha below 1 over a screen-space checkerboard of 8-pixel squares, 40 % and 60 % gray. Below 1×, the area filter averages straight (not premultiplied) color and alpha.

### D-61 · AVIF alpha is not shown yet · Default
- **Context:** AVIF keeps alpha in a separate auxiliary image, and FFmpeg 8.1 decodes only the color image through the normal path.
- **Decision:** AVIF images show their color planes, decoded and tested like video; their alpha is ignored for now. Merging the alpha item comes when it's needed, e.g. through FFmpeg's stream groups or libavif.

## M3

### D-62 · Relative linear light and the two-step display path · Default
- **Decision:**
  - Linear light is relative, with 1.0 = reference white: 100 cd/m² for SDR transfers, 203 cd/m² (BT.2408) for PQ and HLG.
  - EOTFs: SDR BT.709 video uses BT.1886 (gamma 2.4). sRGB and gamma 2.2 use their own curves. HLG uses its OOTF for a 1000 cd/m² display (system gamma 1.2). PQ codes above 1 saturate at 10 000 cd/m².
  - **Decode thread:** linear light in BT.2020, plus normalized code values for channel views, both in `Rgba16Float`.
  - **View shader:** exposure, tone mapping, BT.709/sRGB display primaries, sRGB encoding. Area averaging below 1× happens in linear light.
  - All the math lives in `nitpix-core::colorimetry`, mirrored in `color.wgsl`.

### D-63 · Tone mapping · Default
- **Decision:** For PQ/HLG sources only, with a toggle: extended Reinhard on max(R, G, B), which keeps hue.
  - The peak comes from the mastering display's maximum luminance, else MaxCLL, else 1000 cd/m², divided by 203.
  - That peak maps to display white. SDR sources are never tone mapped.

## M3a

### D-64 · Vulkan Video spike on Intel: VAAPI stays · Default
- **Result of D-11:** on the Intel test machine (Raptor Lake-P, Mesa ANV, iHD 26.2.4), FFmpeg 8.1's Vulkan decoder doesn't start: "Device does not support the VK_KHR_video_decode_queue extension". VAAPI decodes every corpus clip.
- **Decision:** Intel and AMD keep VAAPI → DMA-BUF → Vulkan import. Look at Vulkan Video again when ANV exposes video decode by default.

### D-65 · NVIDIA zero-copy is deferred · Default
- **Context:** D-08 (NitPix creates the VkDevice for FFmpeg's Vulkan Video decoder) needs an NVIDIA GPU to build and test against, and there is none on the development machine.
- **Decision:** NVIDIA on Linux uses the copy path (CUDA or software decode, then upload) until the D-08 device setup can be built on real hardware. It isn't written blind. The M3a NVIDIA criteria stay open as [HW] items.

### D-66 · How DMA-BUF frames are imported · Default
- **Result of D-09:** each plane is imported as its own integer texture (R8/RG8 for NV12, R16/RG16 for P010), through wgpu-hal's `texture_from_dmabuf_fd` and `create_texture_from_hal`. Those are the same texture formats the copy path uploads, so `to_working.wgsl` is shared and the two paths give bit-identical results. wgpu's multi-planar NV12/P010 textures would need a different shader path for no gain.
- **Result of D-10:** FFmpeg maps the surface to DRM PRIME with one layer per plane. A frame whose layers carry more than one plane (e.g. a CCS aux plane) isn't imported; that source switches to the copy path with a warning. iHD exports single-plane layers.
- `hwcontext_drm.h` isn't in the generated FFmpeg bindings, so its structs are mirrored by hand in `nitpix-media::ffmpeg::hw`, with a test on their sizes.
- There is no `trait HwInterop` yet: frames carry a `FrameStorage::HwSurface` handle, and the converter imports the handle types it knows (`DmaBufFrame` on Linux). M3b adds the Windows handle the same way; a trait comes if a third implementation needs one.

### D-67 · Zero-copy frame lifetime and fallbacks · Default
- **Decision:**
  - Zero-copy is on when hardware decoding is VAAPI and the wgpu device has `VULKAN_EXTERNAL_MEMORY_DMA_BUF` (requested at device creation when the adapter has it). `--no-zero-copy` turns it off to compare with the copy path.
  - The decode thread imports and converts each frame right away, waits for that GPU submission, and then gives the surface back to the decoder. The UI only ever holds the converted textures, so the decoder's fixed VAAPI surface pool never runs dry.
  - Zero-copy frames aren't kept in the decoded-frame cache (D-20); the converted textures are.
  - The inspector needs CPU samples. When the shown frame has none and playback is paused, that one frame is decoded again on the copy path. The download is counted like any other.
  - Every failure (export, an unsupported surface format, import) is logged once, and that source continues on the copy path from the same frame. A device without DMA-BUF import is logged once at startup.
  - Bytes downloaded from hardware frames are counted (`nitpix_media::downloaded_bytes`), shown in the System panel and logged at exit.

### D-68 · Pooled conversion outputs · Default
- **Context:** allocating the two `Rgba16Float` output textures for each 4K frame (132 MB, which the kernel zeroes) took about 40 ms, 10× the conversion itself.
- **Decision:** each converter keeps up to four spare output pairs of the current size. A pair goes back to the pool when the last clone of its `DisplayTexture` is dropped; wgpu orders reuse after any GPU work still reading it.

### D-69 · Views read code values only for Y, U and V · Default
- **Context:** below 1× the view shader averages every covered source texel (D-07), so a minified 4K view reads the whole frame on every UI frame.
- **Decision:** the second texture (code values) is only read for the Y, U and V channel views. Output is unchanged; a 4×4K grid plays about 35 % faster on the Intel iGPU.

### D-70 · Check for libva before trying VAAPI · Default
- **Context:** the pinned FFmpeg build loads libva through generated stubs that abort the process when `libva.so.2` or `libva-drm.so.2` is missing. On a Linux system without libva (e.g. the Nix devShell), automatic hardware decoding crashed instead of falling back.
- **Decision:** before creating a VAAPI device, NitPix `dlopen`s both libraries once. If either is missing, VAAPI is skipped with one log line and the next decoder is tried.

## Scope

### D-71 · Analysis only: no generative or processing features · Accepted
- **Context:** the maintainer narrowed NitPix to an analysis tool. Generating or altering content (upscaling, filtering, encoding, ML models, plugins that process frames) is out of scope.
- **Decision:**
  - Removed from the plan:
    - R-25 to R-35 and R-39 (pipelines, scaler/downscale/filter/ONNX/encode nodes, plugins, per-node info);
    - N-03;
    - milestones M6 to M9;
    - the "add scale node" action in R-41;
    - ONNX Runtime in releases.
  - VMAF (R-19) is analysis and moves to M4.
  - Removed from the code:
    - the `Node` trait, `Pipeline` and their error variants in `nitpix-core`;
    - the `nitpix-nodes` crate (pass-through node);
    - the `nitpix-ffi` crate (plugin ABI placeholder).
  - Superseded: D-06, D-36 and D-37 fully, and parts of D-03, D-15, D-17 and D-18 (each says which).
  - Variants to compare are made with other tools and opened as files. Different resolutions are shown together (R-40), but metrics need equal sizes (R-41), so a scaled variant has to be made outside NitPix.
  - Screenshots, metric export and session files (R-22, R-23) record analysis results and stay.

### D-72 · M3b deferred until a Windows machine is set up · Accepted
- **Context:** every M3b criterion is [HW] on the Windows test machine, and none is configured, so D3D12 interop could only be written blind and cross-compiled.
- **Decision:** like NVIDIA zero-copy (D-65), M3b waits for hardware. M4 starts now; Windows uses the copy path.

## M4

### D-73 · Metric reference data and inputs · Default
- **Reference data:** `cargo xtask gen-testdata --metrics` re-encodes three corpus clips at low quality (8-bit 4:2:0, 10-bit 4:2:0 PQ, 10-bit 4:4:4). It stores the pinned FFmpeg's per-frame `psnr` and `ssim` metadata and libvmaf's JSON log (VMAF, `float_ms_ssim`) next to them, so tests need no FFmpeg binary.
- **Inputs:** every metric reads a frame's color components at native bit depth. NV12/P010 compare with planar 4:2:0 of the same depth, and alpha is ignored. Metrics refuse float formats and different sample layouts, with the reason shown (R-41).
- **MS-SSIM** runs on luma only, as libvmaf does, so it isn't available for RGB sources; PSNR and SSIM handle RGB per component as FFmpeg does.
- **Precision:** the CPU references follow FFmpeg and libvmaf (integer sums for SSIM; libvmaf's float/double mix for MS-SSIM). They match to about 1e-6, 1000× inside N-05.

### D-74 · Region of interest on even pixels · Default
- **Decision:** the metrics region (R-21) is in reference pixels, snapped to even coordinates and sizes, except where it reaches the frame's right or bottom edge. Every chroma sample of 4:2:0 and 4:2:2 sources then belongs entirely inside or outside the region. `Frame::crop` refuses regions off the chroma grid.

### D-75 · How metrics are computed in the app · Default
- **Decision:**
  - A background job opens every source again, on the copy path (metrics need CPU samples, and zero-copy frames have none). For each reference frame it takes the frame every other source shows at the same timeline time (D-14), so offsets and frame rates are honoured.
  - PSNR, SSIM and MS-SSIM run on the GPU kernels; the CPU versions are the test references.
  - VMAF is opt-in, because it runs on the CPU and is slow. Its per-frame scores arrive when the clip is done, since the libvmaf filter only writes them at the end.
  - Changing the reference, a source, an offset, the region or the VMAF switch restarts the job. Results stream into the panel and the graph as they come.
  - **PSNR shown:** the first component (Y, or R for RGB) and the sample-weighted average over all components, as FFmpeg's `psnr_y` / `psnr_avg`.
  - **Pending:** PSNR-RGB of YUV sources and FLIP need an explicit YUV→RGB step; they come with FLIP.

### D-76 · What the difference view shows · Default
- **Decision:** the Difference layout (R-17) shows |reference − one chosen source|, pixel for pixel; the source's manual alignment is ignored, and sizes must be equal (R-41).
  - Both sources go through the same display step (channel, exposure, and the reference's tone-mapping peak), and the difference is taken per texel of the display values. So the Y, U and V channel views show code-value differences, and the color views show what changes on screen.
  - Below 1× the per-texel differences are area-averaged, so differences don't cancel out as they would when averaging the images first.
  - **Amplification:** 1× to 256×.
  - **Color mode:** |ΔR|, |ΔG|, |ΔB|.
  - **Heat-map mode:** the largest channel difference through black–red–yellow–white, whose brightness rises steadily.
  - The metrics region (R-21) is outlined on every view and can be drawn with Ctrl+drag.

### D-77 · FLIP: port and reference data · Default
- **Decision:**
  - `nitpix-metrics::flip` ports the CPU path of NVIDIA's `FLIP.h` (BSD-3-Clause, commit d3ab02a) in `f32`, in the same order as the C++ code.
  - LDR-FLIP uses FLIP's default 67 PPD. HDR-FLIP uses ACES and FLIP's automatic exposure range from the reference.
  - **Reference data:** running NVIDIA's tool isn't needed. Its own test (`src/tests/test.py`) records the expected means for its sample images (LDR 0.159693, HDR 0.283547), and the port reproduces both exactly.
  - The sample images are too big for `testdata/`. `cargo xtask fetch-flip-images` downloads them from the pinned commit into `.flip/`, checksum-verified, and `cargo xtask ci` does it too. Without them the test is skipped.

### D-78 · FLIP and PSNR-RGB inputs · Default
- **FLIP input:** what the view shows before display encoding. That is the display path's linear light (D-62), converted to BT.709 primaries, with colors outside BT.709 clamped to 0. Each source's color override (R-16) applies.
  - SDR sources get LDR-FLIP, which clamps to [0, 1].
  - When the reference is PQ or HLG, HDR-FLIP runs with ACES and FLIP's exposure range from the reference frame; 1.0 = reference white (D-62).
  - PPD is FLIP's default, 67.
  - Through this path (f16 working texture) NVIDIA's sample images give LDR 0.159671 and HDR 0.283547, within N-05.
- **PSNR-RGB (R-18), superseding part of D-04:** for RGB sources, NitPix reports per-component PSNR (R, G, B and their average), as FFmpeg does. For YUV sources it reports PSNR on the coded Y, U and V, and no RGB PSNR. A YUV→RGB step would mix the codec's error with the rounding of a conversion the sources never went through; FLIP covers the visible RGB difference.

## M5

### D-79 · Session files · Default
- **Decision:**
  - A session is pretty-printed JSON with a format version (`nitpix_session: 1`); newer versions are refused with a message.
  - **What it stores:** every source, with its absolute path, raw-video parameters, frame offset, alignment and color override. Also the reference, the active source, the layout, split and difference settings, zoom and center, the timeline position, loop A/B, display settings, the pinned pixel and the metric settings, including the region.
  - Enum values are stored by their Rust variant names. Color descriptions and pixel formats get serde derives behind a `serde` feature of `nitpix-core`.
  - A relative source path is taken relative to the session file, so hand-written sessions can sit next to their media.
  - **Restoring:** sources open asynchronously, so offsets are applied when each source has opened, and the timeline position once all have. Metrics recompute from the same settings, so their values are identical.

### D-80 · Export and file dialogs · Default
- **Decision:**
  - **Screenshot (R-22):** the views exactly as shown, with labels, outlines and the region, cut from a window screenshot and saved as PNG.
  - **Metrics CSV:** one row per reference frame and compared source, with per-component PSNR, MSE and SSIM, the averages, MS-SSIM, FLIP and VMAF.
  - **Metrics JSON:** the same per frame, plus each source's averages (PSNR from the mean MSE, D-24).
  - +∞ is written as `inf` / `"inf"` (D-25), and values not computed are left empty / `null`.
  - **File dialogs:** a path field with a suggested name. A native file dialog would need a new dependency (rule 7).
  - **CLI for scripted checks:** `--session`, and with `--exit-after-frames` also `--save-session`, `--screenshot` and `--export-metrics`.

### D-81 · Keyboard shortcuts · Default
- **Decision:**
  - One table (`shortcuts.rs`) drives both the key handling and the help overlay (F1 or H), so they can't disagree. A test checks that no key is bound twice and that every layout has a key.
  - Letters switch layouts (S, B, G, P, D).
  - 1–4 flips the single view; Shift+1–4 sets the reference.
  - Ctrl+O, Ctrl+S, F12 and Ctrl+E open, save, take a screenshot and export the metrics.

## Release

### D-82 · Release archives and workflow · Default
- **Decision:**
  - `cargo xtask package` builds a release (symbols kept, debug info stripped) and archives it with FFmpeg's libraries, `LICENSE`, FFmpeg's LGPL text and source offer (`licenses/`), `THIRD_PARTY_NOTICES.md` from cargo-about (`about.toml` accepts what `deny.toml` allows) and the README.
    - **Linux:** `nitpix-<version>-linux-x86_64.tar.gz` with `lib/`.
    - **Windows:** `nitpix-<version>-windows-x64.zip` with `ffmpeg\`.
  - `.github/workflows/release.yml` runs it on ubuntu-22.04 (glibc 2.35, D-29) and windows-latest for a `v*` tag, which must match the workspace version. It then publishes a GitHub release with notes from `cargo xtask release-notes`: downloads, glibc baseline, the bundled FFmpeg, and each milestone's status.
  - Package builds put only `$ORIGIN/lib` into the runpath themselves (`NITPIX_PACKAGE`). The development FFmpeg directory is left out.
  - On Linux, rustc's self-contained linker still appends its library search directories after `$ORIGIN/lib`. The bundled libraries come first, so this doesn't change what is loaded.

### D-83 · Shaders that DX12's FXC compiles · Default
- **Context:** on DX12, wgpu compiles WGSL through HLSL with FXC. FXC failed on the view shader with "internal error: argument pulled into unrelated predicate": a `discard` ahead of loops, and functions returning from inside `switch` statements called within those loops. The compute shaders were unaffected.
- **Decision:**
  - Fragment shaders discard once, at the end.
  - Functions they call use if chains with one return instead of `switch`.
  - Small helpers (sRGB, tone mapping) are branch-free with `select`.
  - GitHub's Windows job (WARP) checks this on every push. Moving to DXC would need a new dependency, so FXC stays the compiler until a shader can't be written this way.

## M6–M9

### D-84 · New M6–M9 for features of comparable tools · Accepted
- **Context:** the maintainer asked for what comparable tools offer. Researched: video-compare, YUView, tev, NVIDIA ICAT, MSU VQMT, Elecard Video Quality Estimator and StreamEye, DualView. Kept to analysis features (D-71).
- **Decision:** R-42 to R-56 in four new milestones, reusing the numbers M6–M9, which have been free since D-71:
  - M6: scopes and error maps;
  - M7: viewing aids and codec view;
  - M8: metrics workflow;
  - M9: headless runs, image sequences, reload and frame export.

### D-85 · What the scopes measure · Default
- **Decision:**
  - The scopes and statistics read the shown frame's normalized code values (the `codes` texture): Y/Cb/Cr for YUV sources, R/G/B for RGB. They show what is coded, before any display conversion, as the inspector's code values do (R-38).
  - 256 bins per axis at every bit depth. Log counts are the default (log₁₀(1 + n)), with a switch for linear.
  - The region is the metrics region when the active source has the reference's size, else the whole frame.
  - The error histogram (difference layout) counts the largest channel of |A − B| per pixel, in code steps of the active source's bit depth.
  - Computed on the GPU with `atomicAdd` and read back asynchronously; the panel shows the last result until a new one arrives (rule 5).

### D-86 · Difference modes · Default
- **Decision:** all modes work on the display values, so they show what the eye compares; amplify multiplies before the color mapping.
  - **Color:** |A − B| per channel. **Heat map:** the largest channel of |A − B|.
  - **Signed:** the BT.709 luma of A − B, blue for B brighter, red for A brighter.
  - **Squared:** the largest channel of (A − B)², heat-mapped.
  - **Relative:** the largest channel of |A − B| / (|A| + 0.01), heat-mapped; the 0.01 keeps black from dominating.

### D-87 · Metric maps on demand · Default
- **Decision:**
  - The SSIM and FLIP maps are computed for the shown frame pair only, on a thread of their own that decodes both frames again on the copy path, as the metrics job does. So a map's mean is the frame's SSIM or FLIP value.
  - **SSIM:** the first component (Y, or R for RGB), one value per 8×8 window on FFmpeg's 4-pixel grid, shown as 1 − SSIM on the heat scale (amplify applies). Each pixel takes its nearest window.
  - **FLIP:** one value per pixel, LDR or HDR as for the metric, with FLIP's magma colormap as in NVIDIA's tool.
  - Newer requests replace older ones. While a map is computed, the previous map of the same pair stays on screen with a note naming its frame.

### D-88 · Loupe, stacked layout, swap and speed · Default
- **Decision:**
  - **Loupe (R-46):** M toggles it, or hold Alt. A square inset next to the pointer in every cell shows the same reference position at 8× the view's zoom (16 to 128 screen pixels per pixel, never less than the view), with the pixel grid. It is the view shader with its own geometry, so it shows exactly what the views show. In a split it shows the side its position is on. Without a pointer over the views it follows the pinned pixel.
  - **Stacked (R-47):** sources 1 and 2 above each other (Shift+B), for wide content.
  - **Swap (X):** exchanges the split's sides, or shows other − reference in the difference view. Metrics and the reference stay as they are.
  - **Speed:** 1/8× to 8× in powers of two (`,` `.` `/`, and a menu in the transport bar). Only the clock runs faster or slower; frames are still paired by timeline time (D-14). Saved in session files; older files read as 1× and not swapped.

### D-89 · QP and motion vectors · Default
- **Context:** FFmpeg exports quantizers and motion vectors as frame side data (`export_side_data`), but only from software decoders: QP from H.264, VP9 and MPEG-2; vectors from H.264, MPEG-2, MPEG-4 Part 2 and H.263. The HEVC and AV1 decoders export neither.
- **Decision:**
  - Turning an overlay on reopens every file with the export and software decoding; turning both off reopens them as before. Reopening keeps each source's offset, alignment and color override and the timeline position (the "Software decoding" switch now does the same).
  - The values are converted into `nitpix-core` types (`CodecData`, `QpMap`, `MotionVector`) in `nitpix-media`; no FFmpeg type leaves it.
  - **QP:** each block tinted from green (lowest of the codec's scale) to red (highest), with the frame's mean in the legend. **Vectors:** arrows from the block's position in the reference to its position now; cyan for earlier references, magenta for later ones.
  - **Verification:** FFmpeg has no dump of the values to compare with (ffprobe names the side data only, and `codecview` draws them). The test checks what the H.264 bitstream implies instead: one QP per macroblock tiling the coded frame, values in range, x264's QP offsets (I < P < B), no vectors in I frames, only past references in P frames, future ones in B frames.

### D-90 · Bitstream graphs · Default
- **Decision:**
  - A Bitstream tab plots each source's frame sizes (kB) or bitrate (kbit/s over the trailing second) against timeline time, so sources with different frame rates line up. Keyframes are marked; a click seeks.
  - Sizes and key flags come from the frame index (packet sizes, D-19). Sources indexed by decoding have no sizes and say so.
  - The reference's keyframes are marked under the timeline slider. The transport shows the shown frame's picture type from the decoder (the index doesn't know it).

### D-91 · More metrics through FFmpeg's filters · Default
- **Decision:**
  - VMAF, CAMBI and XPSNR run through FFmpeg's own filters (libvmaf, xpsnr) on a shared two-input graph that takes (distorted, reference) pairs in display order (`ffmpeg/pair.rs`). Options are set one by one, as for VMAF's log path (Windows paths have colons).
  - **VMAF model:** v0.6.1 (default), NEG or 4K, all built into libvmaf.
  - **CAMBI:** libvmaf's banding feature, run with VMAF when chosen.
  - **XPSNR:** per plane from each output frame's `lavfi.xpsnr.*` metadata; the panel shows Y, the exports all three.
  - All three arrive when the job ends, like VMAF.
  - **Reference data:** `cargo xtask gen-testdata --metric-references` recomputes the pinned FFmpeg's results from the committed pairs, without an encoder.
  - The tests match them exactly: same code, same inputs.

### D-92 · ΔE · Default
- **Decision:** one ΔE per frame, chosen by the reference, as FLIP is (D-78):
  - **SDR: CIEDE2000.** The display path's working light is converted to linear BT.709 and clamped (what is shown), then to CIELAB with D65 white.
  - **HDR: ΔE ITP (BT.2124).** BT.2020 light with reference white at 203 cd/m², through ICtCp.
  - The mean over all pixels is computed on the GPU, from the working textures. The CPU reference is `nitpix_metrics::delta_e`; CIEDE2000 is checked against Sharma, Wu and Dalal's 34 test pairs.
  - On by default; it costs about as much as PSNR.

### D-93 · Worst frames · Default
- **Decision:**
  - Per source, the 10 worst frames by a chosen metric are listed in the Metrics panel; a click seeks. Lowest first for qualities, highest first for FLIP, ΔE and CAMBI.
  - Ties keep frame order, and identical frames (PSNR ∞) count as the best.
  - The JSON export lists the 10 worst frames for every metric.

### D-94 · Metrics from the command line · Default
- **Decision:**
  - `nitpix metrics REFERENCE DISTORTED… --out file.csv|json` runs the app's metrics job (`job.rs`, moved out of the UI) without a window. It writes the same CSV and JSON as the app's export and prints each source's averages.
  - **Options:**
    - `--metrics` picks the metrics (PSNR and SSIM always; MS-SSIM, FLIP and ΔE by default);
    - `--vmaf-model`;
    - `--roi`;
    - `--offset` (frames per distorted file, D-14);
    - `--software-decode`.
  - **Exit code** 1 when a source couldn't be compared, or VMAF or XPSNR failed.
  - **GPU:** the high-performance adapter, else the software one. `NITPIX_REQUIRE_SOFTWARE_ADAPTER=1` forces software, as for the GPU tests.

### D-95 · Image sequences · Default
- **Decision:**
  - A directory, or a file name with a `%d` / `%04d` pattern, opens as one video source:
    - a directory takes its PNG, TIFF and EXR files, ordered by the last number in the name;
    - a pattern takes the files that match it.
  - Each frame is read by the still loader when it is needed, keeping D-59's bit-depth rules. A frame of another size or layout is refused when it is reached.
  - **Frame rate:** 24 fps unless set; a sequence's slot row has a "Rate" field that reopens it.
  - The metrics job and `nitpix metrics` open sequences too: both use the same source type as the views.

### D-96 · Reload on change · Default
- **Decision:**
  - A thread checks each source's modification time and size every second. For a sequence it checks the newest time and total size of its directory.
  - A change is acted on once the new stamp has stayed the same for one more check, so a file being written isn't opened half-way.
  - The slot is reopened in place, keeping its offset, alignment and color override; the top bar says so. No new dependency (no file-system notifications).

### D-97 · Frame export · Default
- **Decision:** Ctrl+F (or the top bar) asks for a folder and writes, for each source's shown frame or the metrics region of it:
  - **`_display.png`:** the view shader's output at 1×, with the current channel, exposure and tone mapping. It is the golden-image path (N-04).
  - **`_coded.y4m` / `_coded.png`:** the decoded samples, unchanged. YUV goes to Y4M with its range; NV12 and P010 are written in their planar layouts (D-59). RGB and 8/16-bit gray go to PNG. Others (10/12-bit gray, float) have no unchanged container and are skipped.
  - **`_linear.exr`:** the working light, linear BT.2020 with 1.0 at reference white.
  - The region applies to sources of the reference's size.
  - The work runs on a thread (rule 5). Scripted runs (`--export-frames DIR` with `--exit-after-frames`) wait for it before closing.

### D-98 · FFmpeg libraries are direct dependencies of the binary and its tests · Default
- **Context:** DT_RUNPATH (D-44) only reaches a binary's direct dependencies. The binary's unit-test harness doesn't run the startup version check, so the linker dropped the unused FFmpeg libraries. libavcodec's own dependency on libswresample then couldn't be found.
- **Decision:** the app's build script links every FFmpeg library with `--no-as-needed`, so the binary and its test harness both depend on all of them directly.

## Code quality

### D-99 · Strict lints and code-quality checks · Default
- **Context:** CI ran rustfmt, clippy's default lints and cargo-deny. Nothing checked docs, TOML, scripts, workflows, spelling, unused dependencies, the MSRV or coverage, and nothing kept unwraps and panics out of the app.
- **Decision:** `cargo xtask lint` (and `just lint`) runs every static check; `cargo xtask ci` runs it first.
  - **Rust lints** are set once in the workspace `Cargo.toml` (`[workspace.lints]`) and `clippy.toml`:
    - clippy's `pedantic`, `nursery` and `cargo` groups, the extra rustc lints (`unreachable_pub`, `missing_docs`, `missing_debug_implementations`, `rust_2018_idioms`, …), the rustdoc lints, and about 50 restriction lints picked one by one;
    - the safety lints are `deny`; the rest `warn`, and CI denies every warning;
    - allowed workspace-wide, each with its reason in `Cargo.toml`: `suboptimal_flops`, `cast_precision_loss`, `redundant_pub_crate`, `multiple_crate_versions`, `many_single_char_names` and `similar_names`.
  - **No `unwrap`, `expect` or `panic!` outside tests.** Failures become errors (`?`, `let … else`); a poisoned lock is taken over; a thread that can't be started is reported as an error. Test code may panic: `clippy.toml` allows it in `#[test]` functions, and integration-test helpers say so in one file-level `#![expect]`.
  - **Suppressions are `#[expect(…, reason = "…")]`**, never a bare `#[allow]`, on the smallest item. The exceptions are inner `#![allow]`s where the lint differs between toolchains or test files (float compares in tests, the shared GPU test helpers).
  - **Casts:**
    - lossy casts use `TryFrom` or a helper that states the bound once (`nitpix_core::colorimetry::unit_to_u8`, `nitpix-app/src/numeric.rs`, `c_flag` and `dim` in `nitpix-media::ffmpeg`);
    - code that mirrors a shader's integer arithmetic (the CPU references, rule 9) expects the cast lints with that reason.
  - **Unsafe:** one operation per `unsafe` block, each with its own `// SAFETY:` comment (D-15).
  - **Other checks:**
    - rustdoc with `-D warnings`;
    - clippy on nitpix-core alone (without `serde`);
    - `cargo check` with the `rust-version` toolchain (GitHub installs it; locally it runs when rustup has it);
    - typos, taplo (TOML format, sorted dependency tables), cargo-shear, shellcheck (`scripts/`), `just --fmt`, actionlint and zizmor (workflow security: pinned actions, read-only permissions, no caches in the release workflow);
    - nixfmt, statix and deadnix on `flake.nix` when installed.
  - **Coverage:** `cargo xtask ci --coverage` runs the tests through cargo-llvm-cov and writes `lcov.info`; GitHub uploads it as an artifact. `just coverage` writes an HTML report. There is no threshold.
  - **Tools:** cargo-shear, cargo-llvm-cov, typos, taplo, shellcheck, actionlint, zizmor, nixfmt, statix and deadnix join the pre-approved tools (D-17). The Nix devShell has them all; GitHub installs them with `taiki-e/install-action`. Dependabot keeps the pinned actions and the Cargo dependencies current.

## Look

### D-100 · Theme, font and icons · Default
- **Context:** the app used egui's default style, which looked like a demo.
- **Decision:** everything about the look is in `nitpix-app/src/theme.rs`.
  - **Colors:** dark navy panels and cards with a blue accent (`#2563eb`) for selected controls and main actions. The app is always dark. What surrounds an image is neutral gray, so it doesn't tint how the image's colors are seen.
  - **Sources:** each slot has one color in badges, lists and graphs (blue, orange, teal, magenta). Every pair stays apart with color vision deficiencies, and the slot number is always shown next to the color.
  - **Font:** Inter 4.1 (Regular and SemiBold, OFL-1.1, already allowed by D-18) is built in from `nitpix-app/fonts`; egui's fonts stay as the fallback and for numbers. Release archives carry its license.
  - **Icons** are painted from lines; there is no icon font or new crate.
  - **Layout:** paths are typed under "Add source"; session and export actions are in two menus; each source is a card whose offset, alignment and color override are folded away (the title says when they are changed); "Software decoding" moved to the System section; outcomes of file operations show over the side panel.
