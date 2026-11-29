//! M0: create a device on the software adapter, clear a texture and read it back.
//!
//! CI sets `NITPIX_REQUIRE_SOFTWARE_ADAPTER=1`, so the test fails there unless lavapipe / WARP is
//! used. Without it (developer machines without lavapipe) the test falls back to the default
//! adapter and says so.
//!
//! `NITPIX_EXPECT_HW_ADAPTER=1` (set by `cargo xtask win-test`) asserts that a hardware adapter
//! is visible, e.g. from the Windows machine's SSH session (D-31).

#![expect(clippy::expect_used, clippy::panic, clippy::print_stderr, reason = "test helpers fail by panicking")]

use std::sync::OnceLock;

use nitpix_gpu::{AdapterPreference, GpuContext, clear_and_read_back, list_adapters};

fn env_flag(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| v == "1")
}

/// One context for all tests in this process: creating a Vulkan instance while another thread
/// destroys one crashes inside the system Vulkan loader (D-46).
fn context() -> &'static GpuContext {
    static CONTEXT: OnceLock<GpuContext> = OnceLock::new();
    CONTEXT.get_or_init(|| match GpuContext::new_headless(AdapterPreference::Software) {
        Ok(ctx) => ctx,
        Err(e) if !env_flag("NITPIX_REQUIRE_SOFTWARE_ADAPTER") => {
            eprintln!("no software adapter ({e}); using the default adapter");
            GpuContext::new_headless(AdapterPreference::HighPerformance).expect("no GPU adapter at all")
        }
        Err(e) => panic!("software adapter required but unavailable: {e}"),
    })
}

#[test]
fn clears_texture_and_reads_it_back() {
    let ctx = context();
    println!("adapter: {}", ctx.adapter_summary());
    if env_flag("NITPIX_REQUIRE_SOFTWARE_ADAPTER") {
        assert!(ctx.adapter_summary().is_software(), "expected a software adapter, got {}", ctx.adapter_summary());
    }

    // Values that are exact in 8-bit unorm, so every implementation must agree bit for bit.
    let rgba = [255u8, 51, 0, 255];
    let color = wgpu::Color {
        r: f64::from(rgba[0]) / 255.0,
        g: f64::from(rgba[1]) / 255.0,
        b: f64::from(rgba[2]) / 255.0,
        a: f64::from(rgba[3]) / 255.0,
    };
    // 70 px wide: 280 bytes per row, so the readback has to strip the 256-byte row padding.
    let (width, height) = (70, 3);
    let pixels = clear_and_read_back(ctx, width, height, color).unwrap();
    assert_eq!(pixels.len(), (width * height * 4) as usize);
    for (i, px) in pixels.as_chunks::<4>().0.iter().enumerate() {
        assert_eq!(*px, rgba, "pixel {i}");
    }
}

#[test]
fn lists_adapters() {
    let adapters = list_adapters();
    for a in &adapters {
        println!("adapter: {a}");
    }
    assert!(!adapters.is_empty(), "no adapters on the primary backend");
    if env_flag("NITPIX_EXPECT_HW_ADAPTER") {
        assert!(
            adapters.iter().any(|a| !a.is_software()),
            "only software adapters are visible: {adapters:?} (see D-31)"
        );
    }
}
