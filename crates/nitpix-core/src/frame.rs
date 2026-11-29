//! [`Frame`]: one picture with its format, color description and storage.

use std::any::Any;
use std::fmt;
use std::sync::Arc;

use crate::color::ColorInfo;
use crate::error::{Error, Result};
use crate::format::PixelFormat;
use crate::time::Timestamp;

/// Everything about a frame except its timestamp and pixels. Nodes describe their output with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FrameInfo {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Sample layout.
    pub format: PixelFormat,
    /// Color description.
    pub color: ColorInfo,
}

/// One CPU plane. Rows are `stride` bytes apart; the data is shared, so cloning is cheap.
#[derive(Clone, PartialEq, Eq)]
pub struct Plane {
    data: Arc<[u8]>,
    stride: usize,
}

impl Plane {
    /// A plane of `data` whose rows are `stride` bytes apart.
    pub fn new(data: impl Into<Arc<[u8]>>, stride: usize) -> Self {
        Self { data: data.into(), stride }
    }

    /// The plane's bytes, padding included.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Bytes from the start of one row to the next.
    #[must_use]
    pub const fn stride(&self) -> usize {
        self.stride
    }

    /// Row `y`, including padding up to the stride where the buffer has it (the last row may be
    /// shorter than a full stride). `None` if the row starts past the end of the buffer.
    #[must_use]
    pub fn row(&self, y: usize) -> Option<&[u8]> {
        let start = y.checked_mul(self.stride)?;
        if start >= self.data.len() {
            return None;
        }
        let end = start.saturating_add(self.stride).min(self.data.len());
        Some(&self.data[start..end])
    }
}

impl fmt::Debug for Plane {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plane").field("len", &self.data.len()).field("stride", &self.stride).finish()
    }
}

macro_rules! opaque_handle {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone)]
        pub struct $name {
            inner: Arc<dyn Any + Send + Sync>,
            type_name: &'static str,
        }

        impl $name {
            /// Wraps `value`.
            pub fn new<T: Any + Send + Sync>(value: T) -> Self {
                Self { inner: Arc::new(value), type_name: std::any::type_name::<T>() }
            }

            /// The wrapped value, if it is a `T`.
            pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
                self.inner.downcast_ref::<T>()
            }

            /// Name of the wrapped type, for logs.
            pub const fn type_name(&self) -> &'static str {
                self.type_name
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(stringify!($name)).field(&self.type_name).finish()
            }
        }
    };
}

opaque_handle!(
    /// A GPU texture owned by `nitpix-gpu`, which downcasts it to its own type (D-05).
    GpuHandle
);

opaque_handle!(
    /// A hardware decoder surface (e.g. a reference to an FFmpeg `AVFrame`) owned by
    /// `nitpix-media` / `nitpix-gpu`, which downcast it to their own types (D-05).
    HwHandle
);

/// Where a frame's pixels live.
#[derive(Clone, Debug)]
pub enum FrameStorage {
    /// Planes at native bit depth, laid out as described in [`crate::format`].
    Cpu(Vec<Plane>),
    /// A GPU texture.
    Gpu(GpuHandle),
    /// A hardware decoder surface.
    HwSurface(HwHandle),
}

/// A picture. Cloning shares the pixel data.
#[derive(Clone, Debug)]
pub struct Frame {
    /// Presentation timestamp.
    pub pts: Timestamp,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Sample layout.
    pub format: PixelFormat,
    /// Color description.
    pub color: ColorInfo,
    /// The pixels.
    pub storage: FrameStorage,
}

impl Frame {
    /// Builds a frame. CPU storage is checked against the format: plane count, strides and
    /// buffer lengths. GPU and hardware storage can't be checked here.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidFrame`] for an empty frame or CPU planes that don't match the format.
    pub fn new(pts: Timestamp, info: FrameInfo, storage: FrameStorage) -> Result<Self> {
        if info.width == 0 || info.height == 0 {
            return Err(Error::InvalidFrame(format!("empty frame {}×{}", info.width, info.height)));
        }
        if let FrameStorage::Cpu(planes) = &storage {
            validate_planes(&info, planes)?;
        }
        Ok(Self { pts, width: info.width, height: info.height, format: info.format, color: info.color, storage })
    }

    /// The frame's size, format and color, without the pixels.
    #[must_use]
    pub const fn info(&self) -> FrameInfo {
        FrameInfo { width: self.width, height: self.height, format: self.format, color: self.color }
    }

    /// The CPU planes, or `None` for GPU and hardware frames.
    #[must_use]
    pub fn cpu_planes(&self) -> Option<&[Plane]> {
        match &self.storage {
            FrameStorage::Cpu(planes) => Some(planes),
            _ => None,
        }
    }

    /// The CPU frame's `w × h` region at `(x, y)`, as a new frame (R-21). The region must lie on
    /// the chroma subsampling grid (e.g. even for 4:2:0) unless it reaches the frame's right or
    /// bottom edge, so every chroma sample in it belongs to the same pixels as before.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidFrame`] when the frame has no CPU planes, or the region is empty, outside
    /// the frame or off the chroma grid.
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Result<Self> {
        let planes = self.cpu_planes().ok_or_else(|| Error::InvalidFrame("cropping needs CPU planes".into()))?;
        if w == 0 || h == 0 || x + w > self.width || y + h > self.height {
            return Err(Error::InvalidFrame(format!(
                "region {w}×{h} at {x},{y} outside {}×{}",
                self.width, self.height
            )));
        }
        let mut out = Vec::with_capacity(planes.len());
        for (i, layout) in self.format.planes().iter().enumerate() {
            let (sx, sy) = (1u32 << layout.shift_x, 1u32 << layout.shift_y);
            let aligned = |start: u32, len: u32, full: u32, step: u32| {
                start.is_multiple_of(step) && (len.is_multiple_of(step) || start + len == full)
            };
            if !aligned(x, w, self.width, sx) || !aligned(y, h, self.height, sy) {
                return Err(Error::InvalidFrame(format!(
                    "region {w}×{h} at {x},{y} is not on the {sx}×{sy} chroma grid"
                )));
            }
            let bytes = usize::from(layout.components) * self.format.sample_bytes();
            let (px, py) = ((x / sx) as usize, (y / sy) as usize);
            let (pw, ph) = (w.div_ceil(sx) as usize, h.div_ceil(sy) as usize);
            let mut data = Vec::with_capacity(pw * ph * bytes);
            for row in py..py + ph {
                let src =
                    planes[i].row(row).ok_or_else(|| Error::InvalidFrame(format!("plane {i} has no row {row}")))?;
                data.extend_from_slice(&src[px * bytes..(px + pw) * bytes]);
            }
            out.push(Plane::new(data, pw * bytes));
        }
        Self::new(self.pts, FrameInfo { width: w, height: h, ..self.info() }, FrameStorage::Cpu(out))
    }

    /// The stored samples behind pixel (x, y), one entry per plane, at native bit depth (R-10).
    /// Subsampled planes report the co-sited chroma sample `(x >> shift_x, y >> shift_y)` they
    /// use. `None` outside the frame or for frames without CPU planes.
    #[must_use]
    pub fn samples_at(&self, x: u32, y: u32) -> Option<Vec<PlaneSample>> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let planes = self.cpu_planes()?;
        let format = self.format;
        let bytes = format.sample_bytes();
        let samples = planes
            .iter()
            .zip(format.planes())
            .enumerate()
            .map(|(i, (plane, layout))| {
                let (px, py) = (x >> layout.shift_x, y >> layout.shift_y);
                let base = py as usize * plane.stride() + px as usize * usize::from(layout.components) * bytes;
                let values = (0..usize::from(layout.components))
                    .map(|c| read_sample(format, &plane.data()[base + c * bytes..base + (c + 1) * bytes]))
                    .collect();
                PlaneSample { plane: i, x: px, y: py, values }
            })
            .collect();
        Some(samples)
    }
}

/// One plane's samples behind a pixel.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaneSample {
    /// Index of the plane.
    pub plane: usize,
    /// Position of the sample in its plane (the chroma sample used, for subsampled planes).
    pub x: u32,
    /// Row of the sample in its plane.
    pub y: u32,
    /// One value per interleaved component (e.g. U and V for NV12's second plane).
    pub values: Vec<Sample>,
}

/// One stored sample value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sample {
    /// An integer code value at the format's native bit depth (P010 is shifted down to 10 bit).
    Int(u32),
    /// A floating-point value (half floats are widened).
    Float(f32),
}

fn read_sample(format: PixelFormat, bytes: &[u8]) -> Sample {
    match (format, bytes.len()) {
        (PixelFormat::Rgba32F, _) => Sample::Float(f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
        (PixelFormat::Rgba16F, _) => Sample::Float(f16_to_f32(u16::from_le_bytes([bytes[0], bytes[1]]))),
        (PixelFormat::P010, _) => Sample::Int(u32::from(u16::from_le_bytes([bytes[0], bytes[1]])) >> 6),
        (_, 2) => Sample::Int(u32::from(u16::from_le_bytes([bytes[0], bytes[1]]))),
        _ => Sample::Int(u32::from(bytes[0])),
    }
}

/// IEEE 754 half to single precision.
#[must_use]
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from((h >> 10) & 0x1f);
    let mant = f32::from(h & 0x3ff);
    sign * match exp {
        0 => mant * 2f32.powi(-24),
        31 if mant == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        e => (1.0 + mant / 1024.0) * 2f32.powi(e - 15),
    }
}

fn validate_planes(info: &FrameInfo, planes: &[Plane]) -> Result<()> {
    let expected = info.format.planes().len();
    if planes.len() != expected {
        return Err(Error::InvalidFrame(format!("{} needs {expected} planes, got {}", info.format, planes.len())));
    }
    for (i, plane) in planes.iter().enumerate() {
        // Both are Some: `i` is below the plane count checked above.
        let (_, rows) = info.format.plane_size(i, info.width, info.height).unwrap_or_default();
        let min_stride = info.format.min_stride(i, info.width).unwrap_or_default();
        if plane.stride < min_stride {
            return Err(Error::InvalidFrame(format!(
                "plane {i}: stride {} is below the minimum {min_stride} for {} at width {}",
                plane.stride, info.format, info.width
            )));
        }
        // The last row only needs its pixels, not the padding after them.
        let needed = plane.stride * (rows as usize - 1) + min_stride;
        if plane.data.len() < needed {
            return Err(Error::InvalidFrame(format!("plane {i}: {} bytes, needs at least {needed}", plane.data.len())));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    // Clippy versions differ on float compares in assert_eq!, so this is an allow, not an expect.
    #![allow(clippy::float_cmp, reason = "the tests compare values that are exact by construction")]

    use super::*;
    use crate::time::Rational;

    fn pts0() -> Timestamp {
        Timestamp::new(0, Rational::new(1, 25).unwrap())
    }

    fn info(format: PixelFormat, width: u32, height: u32) -> FrameInfo {
        FrameInfo { width, height, format, color: ColorInfo::default() }
    }

    /// Tightly packed planes for `info`.
    fn planes_for(info: &FrameInfo) -> Vec<Plane> {
        (0..info.format.planes().len())
            .map(|i| {
                let (_, rows) = info.format.plane_size(i, info.width, info.height).unwrap();
                let stride = info.format.min_stride(i, info.width).unwrap();
                Plane::new(vec![0u8; stride * rows as usize], stride)
            })
            .collect()
    }

    #[test]
    fn r_21_crop_keeps_samples_and_chroma_alignment() {
        let i = info(PixelFormat::Yuv420P8, 4, 4);
        let y: Vec<u8> = (0..16).collect();
        let (u, v) = (vec![100, 101, 102, 103], vec![200, 201, 202, 203]);
        let f = Frame::new(pts0(), i, FrameStorage::Cpu(vec![Plane::new(y, 4), Plane::new(u, 2), Plane::new(v, 2)]))
            .unwrap();
        let c = f.crop(2, 2, 2, 2).unwrap();
        let p = c.cpu_planes().unwrap();
        assert_eq!((p[0].data(), p[1].data(), p[2].data()), (&[10u8, 11, 14, 15][..], &[103u8][..], &[203u8][..]));
        assert!(f.crop(1, 0, 2, 2).is_err(), "odd x splits a chroma sample");
        assert!(f.crop(2, 0, 3, 2).is_err(), "outside the frame");
    }

    #[test]
    fn valid_cpu_frames_for_every_format() {
        for format in PixelFormat::ALL {
            let i = info(format, 17, 9);
            let frame = Frame::new(pts0(), i, FrameStorage::Cpu(planes_for(&i))).unwrap();
            assert_eq!(frame.info(), i);
            assert_eq!(frame.cpu_planes().unwrap().len(), format.planes().len());
        }
    }

    #[test]
    fn rejects_wrong_plane_count() {
        let i = info(PixelFormat::Yuv420P8, 16, 16);
        let mut planes = planes_for(&i);
        planes.pop();
        assert!(matches!(Frame::new(pts0(), i, FrameStorage::Cpu(planes)), Err(Error::InvalidFrame(_))));
    }

    #[test]
    fn rejects_short_stride_and_short_buffer() {
        let i = info(PixelFormat::Yuv420P10, 16, 16);
        let mut planes = planes_for(&i);
        planes[0] = Plane::new(vec![0u8; 16 * 16], 16); // 10-bit needs 32 bytes per row
        Frame::new(pts0(), i, FrameStorage::Cpu(planes)).unwrap_err();

        let mut planes = planes_for(&i);
        planes[2] = Plane::new(vec![0u8; 15], 16);
        Frame::new(pts0(), i, FrameStorage::Cpu(planes)).unwrap_err();
    }

    #[test]
    fn accepts_padded_stride_without_trailing_padding() {
        let i = info(PixelFormat::Gray8, 10, 3);
        // stride 16, last row only 10 bytes long
        let plane = Plane::new(vec![0u8; 16 * 2 + 10], 16);
        let frame = Frame::new(pts0(), i, FrameStorage::Cpu(vec![plane])).unwrap();
        let plane = &frame.cpu_planes().unwrap()[0];
        assert_eq!(plane.row(1).map(<[u8]>::len), Some(16));
        assert_eq!(plane.row(2).map(<[u8]>::len), Some(10));
        assert_eq!(plane.row(3), None);
    }

    #[test]
    fn r_10_samples_report_native_values_and_the_chroma_sample_used() {
        // 4x2 yuv420p10: Y = x + 10y, U = 500 + x, V = 600 + x on the 2x1 chroma plane.
        let i = info(PixelFormat::Yuv420P10, 4, 2);
        let y: Vec<u8> =
            (0..2u16).flat_map(|r| (0..4u16).map(move |c| c + 10 * r)).flat_map(u16::to_le_bytes).collect();
        let u: Vec<u8> = [500u16, 501].iter().flat_map(|v| v.to_le_bytes()).collect();
        let v: Vec<u8> = [600u16, 601].iter().flat_map(|v| v.to_le_bytes()).collect();
        let planes = vec![Plane::new(y, 8), Plane::new(u, 4), Plane::new(v, 4)];
        let frame = Frame::new(pts0(), i, FrameStorage::Cpu(planes)).unwrap();
        let s = frame.samples_at(3, 1).unwrap();
        assert_eq!(s[0], PlaneSample { plane: 0, x: 3, y: 1, values: vec![Sample::Int(13)] });
        assert_eq!(s[1], PlaneSample { plane: 1, x: 1, y: 0, values: vec![Sample::Int(501)] });
        assert_eq!(s[2].values, vec![Sample::Int(601)]);
        assert!(frame.samples_at(4, 0).is_none());
    }

    #[test]
    fn p010_samples_are_shifted_to_10_bit_and_uv_interleaved() {
        let i = info(PixelFormat::P010, 2, 2);
        let y: Vec<u8> = [1023u16 << 6; 4].iter().flat_map(|v| v.to_le_bytes()).collect();
        let uv: Vec<u8> = [100u16 << 6, 200 << 6].iter().flat_map(|v| v.to_le_bytes()).collect();
        let frame = Frame::new(pts0(), i, FrameStorage::Cpu(vec![Plane::new(y, 4), Plane::new(uv, 4)])).unwrap();
        let s = frame.samples_at(1, 1).unwrap();
        assert_eq!(s[0].values, vec![Sample::Int(1023)]);
        assert_eq!(s[1].values, vec![Sample::Int(100), Sample::Int(200)]);
    }

    #[test]
    fn f16_decoding() {
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        assert_eq!(f16_to_f32(0x3800), 0.5);
        assert_eq!(f16_to_f32(0xc000), -2.0);
        assert_eq!(f16_to_f32(0x0001), 2f32.powi(-24));
    }

    #[test]
    fn rejects_empty_frame() {
        let i = info(PixelFormat::Rgba8, 0, 4);
        Frame::new(pts0(), i, FrameStorage::Cpu(vec![Plane::new(Vec::new(), 0)])).unwrap_err();
    }

    #[test]
    fn opaque_handles_downcast_to_their_type() {
        struct Texture(u32);
        let frame = Frame::new(pts0(), info(PixelFormat::Rgba16F, 4, 4), FrameStorage::Gpu(GpuHandle::new(Texture(7))))
            .unwrap();
        let FrameStorage::Gpu(handle) = &frame.storage else { panic!("expected GPU storage") };
        assert_eq!(handle.downcast_ref::<Texture>().map(|t| t.0), Some(7));
        assert!(handle.downcast_ref::<u32>().is_none());
        assert!(handle.type_name().ends_with("Texture"));
        assert!(frame.cpu_planes().is_none());

        // Clones share the same value.
        let clone = frame.clone();
        let FrameStorage::Gpu(h2) = &clone.storage else { unreachable!() };
        assert!(std::ptr::eq(handle.downcast_ref::<Texture>().unwrap(), h2.downcast_ref::<Texture>().unwrap()));

        let hw = HwHandle::new(String::from("surface"));
        assert_eq!(hw.downcast_ref::<String>().map(String::as_str), Some("surface"));
    }
}
