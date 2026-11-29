{
  description = "NitPix development shell";

  # Optional: a plain distro setup with rustup, cargo-xwin and cargo-nextest works too.
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    { nixpkgs, rust-overlay, ... }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
      };
      rust = pkgs.rust-bin.stable.latest.default.override {
        extensions = [
          "clippy"
          "rustfmt"
          "rust-src"
          # cargo llvm-cov (`just coverage`, D-99).
          "llvm-tools-preview"
        ];
        # MSVC target for `cargo xtask win-test` / `win-deploy` via cargo-xwin.
        targets = [ "x86_64-pc-windows-msvc" ];
      };
      # Loaded at runtime with dlopen by wgpu and winit.
      runtimeLibs = with pkgs; [
        vulkan-loader
        wayland
        libxkbcommon
        libx11
        libxcursor
        libxi
        libxrandr
      ];
    in
    {
      devShells.${system}.default = pkgs.mkShell {
        packages = with pkgs; [
          rust
          cargo-xwin
          cargo-nextest
          cargo-deny
          cargo-about
          just
          # Code-quality checks run by `cargo xtask lint` (D-99).
          cargo-shear
          cargo-llvm-cov
          typos
          taplo
          shellcheck
          actionlint
          zizmor
          nixfmt
          statix
          deadnix
          # cargo-xwin's cross toolchain: clang-cl, lld-link, llvm-lib
          llvmPackages.clang-unwrapped
          lld
          llvm
          pkg-config
          ffmpeg_8.dev
          vulkan-tools
          vulkan-validation-layers
          zip
          unzip
          openssh
        ];
        LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath runtimeLibs;
        # rusty_ffmpeg's bindgen 0.71 breaks with libclang 22+ (D-43).
        LIBCLANG_PATH = "${pkgs.llvmPackages_21.libclang.lib}/lib";
        VK_LAYER_PATH = "${pkgs.vulkan-validation-layers}/share/vulkan/explicit_layer.d";
        # lavapipe, the software adapter CI uses for GPU and golden tests.
        VK_ADD_DRIVER_FILES = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json";
        shellHook = ''
          if [ ! -e /etc/NIXOS ]; then
            echo "nitpix devShell: host GPU drivers can't load into Nix-built binaries here; GPU code runs on lavapipe." >&2
            echo "  For the real GPU, run the app from a plain distro setup (or through nixGL)." >&2
          fi
        '';
      };

      formatter.${system} = pkgs.nixfmt;
    };
}
