# NitPix

Compare up to four images or videos at pixel level, with objective quality metrics. Linux and Windows.

**Status:** early development. M5 is done: up to four videos or still images compared side by side, in a grid, split or difference view, with synced zoom and playback, HDR tone mapping, channel views, a full pixel inspector, and PSNR, SSIM, MS-SSIM, FLIP and VMAF per frame with a graph; on Linux, VAAPI-decoded frames go to the GPU without a copy. Zero-copy on Windows (M3b) waits for a Windows test machine. Screenshots, metric export (CSV, JSON), session files and keyboard shortcuts (F1) are in. The first release, v0.1, follows M4. See [docs/spec.md](docs/spec.md) for the plan, [docs/decisions.md](docs/decisions.md) for the choices made along the way and [docs/milestones/](docs/milestones/) for progress.

## Build

Needs Rust stable, a Vulkan (Linux) or DX12 (Windows) GPU driver, and libclang 21 or older for the FFmpeg bindings (Arch: `pacman -S clang21` and `export LIBCLANG_PATH=/usr/lib/llvm21/lib`; the Nix devShell sets this up).

```sh
cargo xtask fetch-ffmpeg   # the pinned FFmpeg 8.1.3 LGPL build, into .ffmpeg/
cargo run -p nitpix-app --release -- some-video.mkv
cargo xtask ci             # the same checks GitHub CI runs
```

A [justfile](justfile) has shortcuts for these and more (`just run a.mkv b.mkv`, `just test`, `just lint`, `just clean`); `just` lists them. Its cargo commands run through `scripts/with-libclang`, which uses `LIBCLANG_PATH` if set, else a system LLVM 21–18, else the libclang the Nix flake pins.

`NITPIX_FFMPEG_DIR=/path/to/lib` runs NitPix with another FFmpeg 8.x build, e.g. a GPL one with x264/x265.

`cargo xtask ci` runs the GPU tests on the software adapter, as CI does. It needs lavapipe (`vulkan-swrast` on Arch, `mesa-vulkan-drivers` on Debian/Ubuntu) and `cargo-deny`. `--any-adapter` uses your GPU instead, `--no-deny` skips the license check, and `--windows` also runs the tests on the Windows machine. With cargo-xwin installed (the Nix devShell has it), it also runs clippy for the Windows target, so Linux-only code is caught without a Windows machine; `--no-cross` skips that.

### Releases

`cargo xtask package` builds the release archive for the current platform (it needs `cargo-about`). Pushing a `v*` tag that matches the workspace version (e.g. `v0.1.0`) runs `.github/workflows/release.yml`, which builds the Linux and Windows archives and publishes them as a GitHub release.

### Nix

`nix develop` gives a shell with the pinned toolchain, cargo-xwin, cargo-nextest, cargo-deny and lavapipe. On non-NixOS hosts, binaries built in that shell can't load the host's GPU drivers, so GPU code runs on lavapipe there. Run the app from a plain setup to use the real GPU.

### Testing on Windows from Linux

`cargo xtask win-test` cross-compiles the tests with cargo-xwin, runs them on a Windows machine over SSH (it needs an OpenSSH server and `cargo-nextest`, but no Rust) and copies the JUnit results back. `cargo xtask win-deploy` builds and unpacks a release there. Configure the machine in `.cargo/xtask.toml`; `.cargo/xtask.toml.example` shows the format.

## License

MIT, see [LICENSE](LICENSE).
