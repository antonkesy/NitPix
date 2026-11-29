# Shortcuts for common tasks. `just` lists them.
# Cargo runs through scripts/with-libclang, which finds the libclang 21 or older the FFmpeg bindings
# need (D-43). Building also needs the pinned FFmpeg (`just ffmpeg`).

cargo := "scripts/with-libclang cargo"

# List the recipes
default:
    @just --list --unsorted

# Run the app (release build), e.g. `just run a.mkv b.mkv --layout side`
run *args:
    {{ cargo }} run -p nitpix-app --release -- {{ args }}

# Run the app (debug build)
run-debug *args:
    {{ cargo }} run -p nitpix-app -- {{ args }}

# Build the workspace (debug)
build:
    {{ cargo }} build --workspace

# Build the app (release)
release:
    {{ cargo }} build -p nitpix-app --release

# Run the tests, e.g. `just test -p nitpix-media`
test *args:
    {{ cargo }} test {{ if args == "" { "--workspace" } else { args } }}

# Run the tests on the real GPU, expecting hardware decoding and zero-copy
test-hw *args:
    NITPIX_EXPECT_HW_DECODE=1 {{ cargo }} test {{ if args == "" { "--workspace" } else { args } }}

# The static checks of `just ci`: fmt, clippy, rustdoc, MSRV, typos, TOML, workflows, ...
lint *args:
    {{ cargo }} xtask lint {{ args }}

# Test coverage as HTML in <target>/llvm-cov/html (needs cargo-llvm-cov, in the Nix devShell)
coverage *args:
    {{ cargo }} llvm-cov --workspace --no-fail-fast --html {{ args }}

# Format the code
fmt:
    {{ cargo }} fmt --all

# The same checks GitHub CI runs, e.g. `just ci --any-adapter`
ci *args:
    {{ cargo }} xtask ci {{ args }}

# Remove build output
clean:
    {{ cargo }} clean

# Download the pinned FFmpeg build into .ffmpeg/
ffmpeg *args:
    {{ cargo }} xtask fetch-ffmpeg {{ args }}

# Regenerate the test corpus in testdata/
testdata:
    {{ cargo }} xtask gen-testdata

# By default the clips go next to the README's sessions, so `just run --session
# docs/images/sessions/hero.json` opens them. Needs an FFmpeg with libx264, libx265 and libsvtav1
# (or set NITPIX_GEN_FFMPEG).
#
# Encode example clips: a reference and its x264, x265 and SVT-AV1 encodes
examples dir="docs/images/sessions" seconds="4":
    #!/usr/bin/env bash
    set -euo pipefail
    ffmpeg="${NITPIX_GEN_FFMPEG:-ffmpeg}"
    encoders="$("$ffmpeg" -hide_banner -encoders 2>/dev/null || true)"
    for encoder in libx264 libx265 libsvtav1; do
        grep -qw "$encoder" <<<"$encoders" \
            || { echo "$ffmpeg has no $encoder; install a full FFmpeg or set NITPIX_GEN_FFMPEG" >&2; exit 1; }
    done
    mkdir -p "{{ dir }}"
    cd "{{ dir }}"
    run() { echo "==> $1"; "$ffmpeg" -hide_banner -loglevel error -y "${@:2}" "$1"; }
    run reference.mp4 -f lavfi -i "mandelbrot=size=1920x1080:rate=30" -t {{ seconds }} \
        -pix_fmt yuv420p -c:v libx264 -crf 8 -preset slow
    run x264_crf38.mp4 -i reference.mp4 -c:v libx264 -crf 38
    run x265_crf36.mp4 -i reference.mp4 -c:v libx265 -crf 36 -x265-params log-level=error
    SVT_LOG=1 run av1_crf52.mp4 -i reference.mp4 -c:v libsvtav1 -crf 52
    echo "examples in {{ dir }}: reference.mp4 x264_crf38.mp4 x265_crf36.mp4 av1_crf52.mp4"

# The README's `hero` session: the four clips in a 2×2 grid with metrics on. Extra arguments go to
# the app, e.g. `just demo --layout diff`.
#
# Open the example clips to compare (encodes them first if they are missing)
demo *args:
    #!/usr/bin/env bash
    set -euo pipefail
    dir=docs/images/sessions
    for clip in reference.mp4 x264_crf38.mp4 x265_crf36.mp4 av1_crf52.mp4; do
        if [ ! -f "$dir/$clip" ]; then
            "{{ just_executable() }}" examples
            break
        fi
    done
    {{ cargo }} run -p nitpix-app --release -- --session "$dir/hero.json" {{ args }}

# Regenerate the golden images after an intended display change
golden:
    NITPIX_UPDATE_GOLDEN=1 {{ cargo }} test -p nitpix-media --test golden

# Run the tests on the Windows machine
win-test *args:
    {{ cargo }} xtask win-test {{ args }}

# Build a release and unpack it on the Windows machine
win-deploy:
    {{ cargo }} xtask win-deploy

# Shell with the pinned toolchain (GPU code runs on lavapipe there)
shell:
    nix develop
