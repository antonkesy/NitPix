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
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub color: ColorInfo,
}

/// One CPU plane. Rows are `stride` bytes apart; the data is shared, so cloning is cheap.
#[derive(Clone, PartialEq, Eq)]
pub struct Plane {
    data: Arc<[u8]>,
    stride: usize,
}

impl Plane {
    pub fn new(data: impl Into<Arc<[u8]>>, stride: usize) -> Self {
        Self { data: data.into(), stride }
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn stride(&self) -> usize {
        self.stride
    }

    /// Row `y`, including padding up to the stride where the buffer has it (the last row may be
    /// shorter than a full stride). `None` if the row starts past the end of the buffer.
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
            pub fn new<T: Any + Send + Sync>(value: T) -> Self {
                Self { inner: Arc::new(value), type_name: std::any::type_name::<T>() }
            }

            pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
                self.inner.downcast_ref::<T>()
            }

            pub fn type_name(&self) -> &'static str {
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

#[derive(Clone, Debug)]
pub enum FrameStorage {
    /// Planes at native bit depth, laid out as described in [`crate::format`].
    Cpu(Vec<Plane>),
    Gpu(GpuHandle),
    HwSurface(HwHandle),
}

/// A picture. Cloning shares the pixel data.
#[derive(Clone, Debug)]
pub struct Frame {
    pub pts: Timestamp,
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub color: ColorInfo,
    pub storage: FrameStorage,
}

impl Frame {
    /// Builds a frame. CPU storage is checked against the format: plane count, strides and
    /// buffer lengths. GPU and hardware storage can't be checked here.
    pub fn new(pts: Timestamp, info: FrameInfo, storage: FrameStorage) -> Result<Self> {
        if info.width == 0 || info.height == 0 {
            return Err(Error::InvalidFrame(format!("empty frame {}×{}", info.width, info.height)));
        }
        if let FrameStorage::Cpu(planes) = &storage {
            validate_planes(&info, planes)?;
        }
        Ok(Self { pts, width: info.width, height: info.height, format: info.format, color: info.color, storage })
    }

    pub fn info(&self) -> FrameInfo {
        FrameInfo { width: self.width, height: self.height, format: self.format, color: self.color }
    }

    pub fn cpu_planes(&self) -> Option<&[Plane]> {
        match &self.storage {
            FrameStorage::Cpu(planes) => Some(planes),
            _ => None,
        }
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
        assert!(Frame::new(pts0(), i, FrameStorage::Cpu(planes)).is_err());

        let mut planes = planes_for(&i);
        planes[2] = Plane::new(vec![0u8; 15], 16);
        assert!(Frame::new(pts0(), i, FrameStorage::Cpu(planes)).is_err());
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
    fn rejects_empty_frame() {
        let i = info(PixelFormat::Rgba8, 0, 4);
        assert!(Frame::new(pts0(), i, FrameStorage::Cpu(vec![Plane::new(Vec::new(), 0)])).is_err());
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
