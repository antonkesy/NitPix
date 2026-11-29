//! Still images as one-frame sources (R-01).
//!
//! PNG, TIFF and EXR are read with the `image` crate at native bit depth. Every other format,
//! notably JPEG and AVIF, goes through FFmpeg like video, so their YCbCr samples stay as coded
//! instead of being converted to RGB by an image decoder (rule 6, D-59).

use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageReader};
use nitpix_core::{
    ColorInfo, ColorRange, Frame, FrameInfo, FrameStorage, Matrix, PixelFormat, Plane, Rational, Timestamp, Transfer,
};

use crate::info::{ColorNames, DecoderInfo, FrameMeta, HdrInfo, MediaInfo, VideoInfo};
use crate::{DecodedFrame, Error, FrameIndex};

/// Extensions read with the `image` crate.
const IMAGE_EXTENSIONS: &[&str] = &["png", "tif", "tiff", "exr"];

/// Whether `path` has an image extension the still loader reads (PNG, TIFF, EXR).
#[must_use]
pub fn is_still_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// A loaded image: one frame, always ready.
#[derive(Debug)]
pub struct Still {
    info: MediaInfo,
    index: FrameIndex,
    frame: DecodedFrame,
}

impl Still {
    /// Loads an image.
    ///
    /// # Errors
    ///
    /// [`Error::Open`] when the file can't be read or decoded, or its layout has no NitPix format.
    pub fn open(path: &Path) -> Result<Self, Error> {
        let open_err = |message: String| Error::Open { path: path.to_owned(), message };
        let reader = ImageReader::open(path).map_err(|e| open_err(e.to_string()))?;
        let reader = reader.with_guessed_format().map_err(|e| open_err(e.to_string()))?;
        let codec = reader.format().map_or_else(|| "unknown".to_owned(), |f| format!("{f:?}").to_lowercase());
        let image = reader.decode().map_err(|e| open_err(e.to_string()))?;
        let (format, planes) =
            planes(&image).ok_or_else(|| open_err(format!("unsupported image layout {:?}", image.color())))?;

        let color = ColorInfo {
            // Images store full-range values; EXR stores linear light. Nothing else is tagged
            // in a way NitPix reads yet (ICC profiles are M3), so the rest stays unset.
            range: ColorRange::Full,
            matrix: if format.is_yuv() { Matrix::Unspecified } else { Matrix::Identity },
            transfer: if codec == "openexr" { Transfer::Linear } else { Transfer::Unspecified },
            ..Default::default()
        };
        let (width, height) = (image.width(), image.height());
        let time_base = Rational { num: 1, den: 1 };
        let pts = Timestamp::new(0, time_base);
        let frame = Frame::new(pts, FrameInfo { width, height, format, color }, FrameStorage::Cpu(planes))?;
        let meta = FrameMeta {
            number: 0,
            pts,
            dts: None,
            picture_type: 'I',
            key_frame: true,
            packet_size: None,
            side_data: Vec::new(),
            codec_data: None,
            color,
        };
        let info = media_info(path, &codec, &frame);
        Ok(Self {
            info,
            index: FrameIndex::from_decoded(vec![(0, true)], time_base),
            frame: DecodedFrame { frame, meta },
        })
    }

    /// What the image is, as for a video file.
    #[must_use]
    pub const fn info(&self) -> &MediaInfo {
        &self.info
    }

    /// One frame.
    #[must_use]
    pub const fn index(&self) -> &FrameIndex {
        &self.index
    }

    /// The image, as frame 0.
    ///
    /// # Errors
    ///
    /// [`Error::FrameOutOfRange`] for any other number.
    pub fn frame(&self, number: usize) -> Result<DecodedFrame, Error> {
        if number == 0 { Ok(self.frame.clone()) } else { Err(Error::FrameOutOfRange { number, count: 1 }) }
    }
}

/// The image's samples as NitPix planes, keeping their bit depth. Gray+alpha has no NitPix
/// layout and becomes RGBA with the gray value in R, G and B; RGB float gets an opaque alpha. Both
/// are layout changes only (D-59).
fn planes(image: &DynamicImage) -> Option<(PixelFormat, Vec<Plane>)> {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let le16 = |values: &[u16]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let (format, data, stride) = match image {
        DynamicImage::ImageLuma8(i) => (PixelFormat::Gray8, i.as_raw().clone(), w),
        DynamicImage::ImageRgb8(i) => (PixelFormat::Rgb8, i.as_raw().clone(), w * 3),
        DynamicImage::ImageRgba8(i) => (PixelFormat::Rgba8, i.as_raw().clone(), w * 4),
        DynamicImage::ImageLumaA8(i) => {
            let data = i.as_raw().as_chunks::<2>().0.iter().flat_map(|&[g, a]| [g, g, g, a]).collect();
            (PixelFormat::Rgba8, data, w * 4)
        }
        DynamicImage::ImageLuma16(i) => (PixelFormat::Gray16, le16(i.as_raw()), w * 2),
        DynamicImage::ImageRgb16(i) => (PixelFormat::Rgb16, le16(i.as_raw()), w * 6),
        DynamicImage::ImageRgba16(i) => (PixelFormat::Rgba16, le16(i.as_raw()), w * 8),
        DynamicImage::ImageLumaA16(i) => {
            let values: Vec<u16> = i.as_raw().as_chunks::<2>().0.iter().flat_map(|&[g, a]| [g, g, g, a]).collect();
            (PixelFormat::Rgba16, le16(&values), w * 8)
        }
        DynamicImage::ImageRgb32F(i) => {
            let data = i
                .as_raw()
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|&[r, g, b]| [r, g, b, 1.0])
                .flat_map(f32::to_le_bytes)
                .collect();
            (PixelFormat::Rgba32F, data, w * 16)
        }
        DynamicImage::ImageRgba32F(i) => {
            (PixelFormat::Rgba32F, i.as_raw().iter().flat_map(|v| v.to_le_bytes()).collect(), w * 16)
        }
        _ => return None,
    };
    debug_assert_eq!(data.len(), stride * h, "the packed image has `height` rows of `stride` bytes");
    Some((format, vec![Plane::new(data, stride)]))
}

fn media_info(path: &Path, codec: &str, frame: &Frame) -> MediaInfo {
    MediaInfo {
        path: PathBuf::from(path),
        file_size: std::fs::metadata(path).ok().map(|m| m.len()),
        container: codec.to_owned(),
        container_long: format!("{} image", codec.to_uppercase()),
        duration_secs: None,
        bit_rate: None,
        video: VideoInfo {
            stream_index: 0,
            codec: codec.to_owned(),
            codec_long: format!("{} image", codec.to_uppercase()),
            profile: None,
            level: None,
            width: frame.width,
            height: frame.height,
            sample_aspect_ratio: Rational::new(1, 1),
            display_aspect_ratio: None,
            pixel_format_name: frame.format.to_string(),
            pixel_format: Some(frame.format),
            bit_depth: Some(frame.format.bit_depth()),
            chroma_subsampling: None,
            color: frame.color,
            color_names: ColorNames {
                primaries: "unknown".into(),
                transfer: if frame.color.transfer == Transfer::Linear { "linear".into() } else { "unknown".into() },
                matrix: if frame.format.is_yuv() { "unknown".into() } else { "gbr".into() },
                range: "pc".into(),
                chroma_location: "unspecified".into(),
            },
            frame_color: frame.color,
            hdr: HdrInfo::default(),
            avg_frame_rate: None,
            r_frame_rate: None,
            time_base: Rational { num: 1, den: 1 },
            frame_count: 1,
            duration_secs: None,
            bit_rate: None,
            decoder: DecoderInfo { name: format!("image-rs {codec}"), hw: None },
        },
    }
}
