//! Shared helpers for the GPU tests.

#![expect(clippy::expect_used, reason = "test helpers fail by panicking")]
#![allow(dead_code, reason = "each test file uses some of the helpers")]

use std::sync::OnceLock;

use nitpix_gpu::{AdapterPreference, GpuContext};

/// One context per process: creating a Vulkan instance while another thread destroys one crashes
/// inside the system Vulkan loader (D-46).
pub(crate) fn context() -> &'static GpuContext {
    static CONTEXT: OnceLock<GpuContext> = OnceLock::new();
    CONTEXT.get_or_init(|| {
        GpuContext::new_headless(AdapterPreference::Software)
            .or_else(|e| {
                if std::env::var_os("NITPIX_REQUIRE_SOFTWARE_ADAPTER").is_some_and(|v| v == "1") {
                    Err(e)
                } else {
                    GpuContext::new_headless(AdapterPreference::HighPerformance)
                }
            })
            .expect("a GPU adapter")
    })
}

/// xorshift, so tests need no RNG crate and are reproducible.
pub(crate) struct Rng(pub u64);

impl Rng {
    pub(crate) const fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// The f16 value nearest to `v` (round to nearest even), for values in the normal range.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "IEEE field arithmetic on known bit ranges"
)]
pub(crate) fn f32_to_f16_bits(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    if v == 0.0 || exp <= 0 {
        return sign;
    }
    let mant = bits & 0x7f_ffff;
    let mut half = (u32::from(sign) << 16 >> 16) | ((exp as u32) << 10) | (mant >> 13);
    let rest = mant & 0x1fff;
    if rest > 0x1000 || (rest == 0x1000 && half & 1 == 1) {
        half += 1;
    }
    half as u16
}
