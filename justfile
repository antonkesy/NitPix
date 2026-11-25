# Shortcuts for common tasks. `just` lists them.
# Cargo runs through scripts/with-libclang, which finds the libclang 21 or older the FFmpeg bindings
# need (D-43). Building also needs the pinned FFmpeg (`just ffmpeg`).

cargo := "scripts/with-libclang cargo"

# List the recipes
default:
    @just --list --unsorted

# Run the app (release build), e.g. `just run a.mkv b.mkv --layout side`
run *args:
    {{cargo}} run -p nitpix-app --release -- {{args}}

# Run the app (debug build)
run-debug *args:
    {{cargo}} run -p nitpix-app -- {{args}}

# Build the workspace (debug)
build:
    {{cargo}} build --workspace

# Build the app (release)
release:
    {{cargo}} build -p nitpix-app --release

# Run the tests, e.g. `just test -p nitpix-media`
test *args:
    {{cargo}} test {{ if args == "" { "--workspace" } else { args } }}

# Run the tests on the real GPU, expecting hardware decoding and zero-copy
test-hw *args:
    NITPIX_EXPECT_HW_DECODE=1 {{cargo}} test {{ if args == "" { "--workspace" } else { args } }}

# Clippy with warnings as errors
lint:
    {{cargo}} clippy --workspace --all-targets -- -D warnings

# Format the code
fmt:
    {{cargo}} fmt --all

# The same checks GitHub CI runs, e.g. `just ci --any-adapter`
ci *args:
    {{cargo}} xtask ci {{args}}

# Remove build output
clean:
    {{cargo}} clean

# Download the pinned FFmpeg build into .ffmpeg/
ffmpeg *args:
    {{cargo}} xtask fetch-ffmpeg {{args}}

# Regenerate the test corpus in testdata/
testdata:
    {{cargo}} xtask gen-testdata

# Regenerate the golden images after an intended display change
golden:
    NITPIX_UPDATE_GOLDEN=1 {{cargo}} test -p nitpix-media --test golden

# Run the tests on the Windows machine
win-test *args:
    {{cargo}} xtask win-test {{args}}

# Build a release and unpack it on the Windows machine
win-deploy:
    {{cargo}} xtask win-deploy

# Shell with the pinned toolchain (GPU code runs on lavapipe there)
shell:
    nix develop
