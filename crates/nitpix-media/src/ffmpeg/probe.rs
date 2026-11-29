//! Building [`MediaInfo`] from FFmpeg's stream and format data (R-36).

use std::path::Path;

use nitpix_core::{ColorInfo, Rational};
use rsmpeg::ffi;

use super::convert::{chroma_location, cstr_or, matrix, pixel_format, pixel_format_name, primaries, range, transfer};
use super::demux::Demuxer;
use crate::info::{ColorNames, ContentLight, DecoderInfo, HdrInfo, MasteringDisplay, MediaInfo, VideoInfo};

/// Everything except what needs decoding or the index: `frame_color`, `frame_count` and
/// `decoder` are filled in by the caller.
pub(crate) fn media_info(path: &Path, demuxer: &Demuxer) -> MediaInfo {
    let ctx = demuxer.context();
    let stream = &ctx.streams()[demuxer.stream_index()];
    let par = stream.codecpar();
    let iformat = ctx.iformat();

    let desc = {
        // SAFETY: av_pix_fmt_desc_get returns a static descriptor or NULL.
        let d = unsafe { ffi::av_pix_fmt_desc_get(par.format) };
        // SAFETY: non-null descriptors are static.
        (!d.is_null()).then(|| unsafe { *d })
    };
    // Like av_guess_sample_aspect_ratio: the container's value wins over the codec's.
    let valid = |r: Option<Rational>| r.filter(|r| r.num > 0);
    let sar = valid(rational(stream.sample_aspect_ratio)).or_else(|| valid(rational(par.sample_aspect_ratio)));
    let dar = sar.and_then(|s| reduce(i64::from(par.width) * s.num, i64::from(par.height) * s.den));

    let codec_long = {
        // SAFETY: avcodec_descriptor_get returns a static descriptor or NULL.
        let d = unsafe { ffi::avcodec_descriptor_get(par.codec_id) };
        // SAFETY: NULL or a static descriptor.
        unsafe { d.as_ref() }.map_or_else(String::new, |d| cstr_or(d.long_name, ""))
    };
    let codec = {
        // SAFETY: avcodec_get_name always returns a static string.
        cstr_or(unsafe { ffi::avcodec_get_name(par.codec_id) }, "unknown")
    };
    // SAFETY: avcodec_profile_name returns a static string or NULL for unknown profiles.
    let profile = unsafe { ffi::avcodec_profile_name(par.codec_id, par.profile) };
    let profile = (!profile.is_null()).then(|| cstr_or(profile, ""));

    let time_base = demuxer.time_base();
    let tb = time_base.as_f64();
    let stream_duration = (stream.duration != ffi::AV_NOPTS_VALUE).then(|| stream.duration as f64 * tb);
    let format_duration =
        (ctx.duration != ffi::AV_NOPTS_VALUE).then(|| ctx.duration as f64 / f64::from(ffi::AV_TIME_BASE));

    MediaInfo {
        path: path.to_owned(),
        file_size: std::fs::metadata(path).ok().map(|m| m.len()),
        container: iformat.name().to_string_lossy().into_owned(),
        container_long: iformat.long_name().to_string_lossy().into_owned(),
        duration_secs: format_duration,
        bit_rate: (ctx.bit_rate > 0).then_some(ctx.bit_rate),
        video: VideoInfo {
            stream_index: demuxer.stream_index(),
            codec,
            codec_long,
            profile,
            level: (par.level != ffi::AV_LEVEL_UNKNOWN).then_some(par.level),
            width: super::dim(par.width),
            height: super::dim(par.height),
            sample_aspect_ratio: sar,
            display_aspect_ratio: dar,
            pixel_format_name: pixel_format_name(par.format),
            pixel_format: pixel_format(par.format).map(|(f, _)| f),
            bit_depth: desc.and_then(|d| u8::try_from(d.comp[0].depth).ok()),
            chroma_subsampling: desc
                .filter(|d| d.nb_components >= 3 && d.flags & u64::from(ffi::AV_PIX_FMT_FLAG_RGB) == 0)
                .map(|d| subsampling(d.log2_chroma_w, d.log2_chroma_h)),
            color: ColorInfo {
                primaries: primaries(par.color_primaries),
                transfer: transfer(par.color_trc),
                matrix: matrix(par.color_space),
                range: range(par.color_range),
                chroma_location: chroma_location(par.chroma_location),
            },
            color_names: color_names(&par),
            frame_color: ColorInfo::default(),
            hdr: stream_hdr(&par),
            avg_frame_rate: rational(stream.avg_frame_rate).filter(|r| r.num != 0),
            r_frame_rate: rational(stream.r_frame_rate).filter(|r| r.num != 0),
            time_base,
            frame_count: 0,
            duration_secs: stream_duration,
            bit_rate: (par.bit_rate > 0).then_some(par.bit_rate),
            decoder: DecoderInfo { name: String::new(), hw: None },
        },
    }
}

fn subsampling(w: u8, h: u8) -> String {
    match (w, h) {
        (0, 0) => "4:4:4".into(),
        (1, 0) => "4:2:2".into(),
        (1, 1) => "4:2:0".into(),
        (2, 0) => "4:1:1".into(),
        (2, 2) => "4:1:0".into(),
        (w, h) => format!("1/{}×1/{}", 1 << w, 1 << h),
    }
}

fn color_names(par: &ffi::AVCodecParameters) -> ColorNames {
    // The av_*_name functions return static strings or NULL for out-of-range values.
    ColorNames {
        // SAFETY: see above.
        primaries: cstr_or(unsafe { ffi::av_color_primaries_name(par.color_primaries) }, "unknown"),
        // SAFETY: see above.
        transfer: cstr_or(unsafe { ffi::av_color_transfer_name(par.color_trc) }, "unknown"),
        // SAFETY: see above.
        matrix: cstr_or(unsafe { ffi::av_color_space_name(par.color_space) }, "unknown"),
        // SAFETY: see above.
        range: cstr_or(unsafe { ffi::av_color_range_name(par.color_range) }, "unknown"),
        // SAFETY: see above.
        chroma_location: cstr_or(unsafe { ffi::av_chroma_location_name(par.chroma_location) }, "unknown"),
    }
}

pub(crate) fn rational(r: ffi::AVRational) -> Option<Rational> {
    Rational::new(i64::from(r.num), i64::from(r.den))
}

fn reduce(num: i64, den: i64) -> Option<Rational> {
    if den == 0 {
        return None;
    }
    // The gcd divides both, so it fits in an i64 unless both are i64::MIN.
    let g = i64::try_from(gcd(num.unsigned_abs(), den.unsigned_abs())).ok()?;
    Rational::new(num / g, den / g)
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a.max(1) } else { gcd(b, a % b) }
}

/// HDR metadata stored with the stream (container or codec configuration).
#[expect(clippy::cast_ptr_alignment, reason = "FFmpeg allocates side data with av_malloc, aligned for any type")]
fn stream_hdr(par: &ffi::AVCodecParameters) -> HdrInfo {
    let get = |t: ffi::AVPacketSideDataType| {
        // SAFETY: coded_side_data has nb_coded_side_data entries; the lookup returns an entry of
        // that array or NULL.
        let sd = unsafe { ffi::av_packet_side_data_get(par.coded_side_data, par.nb_coded_side_data, t) };
        // SAFETY: a returned entry is valid for the lifetime of `par`.
        (!sd.is_null()).then(|| unsafe { *sd })
    };
    HdrInfo {
        mastering_display: get(ffi::AV_PKT_DATA_MASTERING_DISPLAY_METADATA).and_then(|sd| {
            // SAFETY: this side data type holds an AVMasteringDisplayMetadata.
            (sd.size >= size_of::<ffi::AVMasteringDisplayMetadata>())
                .then(|| mastering(unsafe { &*sd.data.cast::<ffi::AVMasteringDisplayMetadata>() }))
                .flatten()
        }),
        content_light: get(ffi::AV_PKT_DATA_CONTENT_LIGHT_LEVEL).and_then(|sd| {
            // SAFETY: this side data type holds an AVContentLightMetadata.
            (sd.size >= size_of::<ffi::AVContentLightMetadata>())
                .then(|| content_light(unsafe { *sd.data.cast::<ffi::AVContentLightMetadata>() }))
        }),
        hdr10_plus: get(ffi::AV_PKT_DATA_DYNAMIC_HDR10_PLUS).is_some(),
        dolby_vision: get(ffi::AV_PKT_DATA_DOVI_CONF).is_some(),
    }
}

/// HDR metadata attached to a decoded frame (SEI / OBU metadata).
#[expect(clippy::cast_ptr_alignment, reason = "FFmpeg allocates side data with av_malloc, aligned for any type")]
pub(crate) fn frame_hdr(frame: &ffi::AVFrame) -> HdrInfo {
    let get = |t: ffi::AVFrameSideDataType| {
        // SAFETY: valid frame; returns one of its side data entries or NULL.
        let sd = unsafe { ffi::av_frame_get_side_data(frame, t) };
        // SAFETY: a returned entry lives as long as the frame.
        (!sd.is_null()).then(|| unsafe { &*sd })
    };
    HdrInfo {
        mastering_display: get(ffi::AV_FRAME_DATA_MASTERING_DISPLAY_METADATA).and_then(|sd| {
            // SAFETY: this side data type holds an AVMasteringDisplayMetadata.
            (sd.size >= size_of::<ffi::AVMasteringDisplayMetadata>())
                .then(|| mastering(unsafe { &*sd.data.cast::<ffi::AVMasteringDisplayMetadata>() }))
                .flatten()
        }),
        content_light: get(ffi::AV_FRAME_DATA_CONTENT_LIGHT_LEVEL).and_then(|sd| {
            // SAFETY: this side data type holds an AVContentLightMetadata.
            (sd.size >= size_of::<ffi::AVContentLightMetadata>())
                .then(|| content_light(unsafe { *sd.data.cast::<ffi::AVContentLightMetadata>() }))
        }),
        hdr10_plus: get(ffi::AV_FRAME_DATA_DYNAMIC_HDR_PLUS).is_some(),
        dolby_vision: get(ffi::AV_FRAME_DATA_DOVI_METADATA).is_some()
            || get(ffi::AV_FRAME_DATA_DOVI_RPU_BUFFER).is_some(),
    }
}

fn mastering(m: &ffi::AVMasteringDisplayMetadata) -> Option<MasteringDisplay> {
    if m.has_primaries == 0 && m.has_luminance == 0 {
        return None;
    }
    let r = |x: ffi::AVRational| rational(x).unwrap_or(Rational { num: 0, den: 1 });
    Some(MasteringDisplay {
        primaries: [0, 1, 2].map(|i| (r(m.display_primaries[i][0]), r(m.display_primaries[i][1]))),
        white_point: (r(m.white_point[0]), r(m.white_point[1])),
        min_luminance: r(m.min_luminance),
        max_luminance: r(m.max_luminance),
    })
}

const fn content_light(c: ffi::AVContentLightMetadata) -> ContentLight {
    ContentLight { max_cll: c.MaxCLL, max_fall: c.MaxFALL }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_aspect_ratio_is_reduced() {
        assert_eq!(reduce(1920, 1080), Rational::new(16, 9));
        assert_eq!(reduce(320 * 4, 180 * 3), Rational::new(64, 27));
        assert_eq!(reduce(1, 0), None);
    }

    #[test]
    fn subsampling_names() {
        assert_eq!(subsampling(1, 1), "4:2:0");
        assert_eq!(subsampling(1, 0), "4:2:2");
        assert_eq!(subsampling(0, 0), "4:4:4");
    }
}
