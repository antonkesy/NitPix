//! Decoding the test corpus, checked against the pinned FFmpeg's own output (`testdata/*.ffprobe.json`
//! and `testdata/*.framecrc`, written by `cargo xtask gen-testdata`).
//!
//! Tests run with software decoding so results don't depend on the machine; hardware decoding is
//! checked separately with `NITPIX_EXPECT_HW_DECODE=1` ([HW]).

#![expect(clippy::expect_used, clippy::panic, clippy::unwrap_used, reason = "test helpers fail by panicking")]

use std::path::PathBuf;

use nitpix_core::{PixelFormat, Rational};
use nitpix_media::{DecodedFrame, HwDecode, OpenOptions, RawVideoOptions, Source};
use serde_json::Value;

const CLIPS: &[&str] = &[
    "h264_420p8_bframes.mp4",
    "h264_422p8.mkv",
    "h264_444p10.mkv",
    "hevc_420p10_pq.mkv",
    "hevc_422p10.mkv",
    "hevc_444p12.mkv",
    "av1_420p8.mp4",
    "av1_420p10.mkv",
    "raw_64x48_yuv420p10le_25.yuv",
    "y4m_64x48_420p8_25.y4m",
];

fn testdata(name: &str) -> PathBuf {
    // Read at runtime, so `win-test`'s remapped workspace is used.
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("run through cargo");
    PathBuf::from(manifest).join("../../testdata").join(name)
}

fn options(name: &str, hw: HwDecode) -> OpenOptions {
    let raw = std::path::Path::new(name).extension().is_some_and(|e| e.eq_ignore_ascii_case("yuv")).then(|| {
        RawVideoOptions {
            width: 64,
            height: 48,
            pixel_format: PixelFormat::Yuv420P10,
            frame_rate: Rational::new(25, 1).unwrap(),
        }
    });
    OpenOptions { hw, raw, ..Default::default() }
}

fn open(name: &str) -> Source {
    Source::open(&testdata(name), options(name, HwDecode::Off)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn ffprobe(name: &str) -> Value {
    let text = std::fs::read_to_string(testdata(&format!("{name}.ffprobe.json"))).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// Adler-32 of every decoded frame, in presentation order, as `ffmpeg -f framecrc` prints them.
fn framecrc(name: &str) -> Vec<u32> {
    std::fs::read_to_string(testdata(&format!("{name}.framecrc")))
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let hex = l.rsplit(", ").next().unwrap().trim_start_matches("0x");
            u32::from_str_radix(hex, 16).unwrap()
        })
        .collect()
}

/// framecrc's checksum: `av_adler32_update(0, data)`, i.e. Adler-32 seeded with 0 instead of 1.
fn adler32(frame: &DecodedFrame) -> u32 {
    let (mut a, mut b) = (0u32, 0u32);
    for plane in frame.frame.cpu_planes().unwrap() {
        for &byte in plane.data() {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
    }
    (b << 16) | a
}

#[test]
fn r_02_r_03_every_clip_decodes_bit_exact() {
    for &name in CLIPS {
        let mut source = open(name);
        let expected = framecrc(name);
        assert_eq!(source.frame_count(), expected.len(), "{name}: frame count");
        for (n, &crc) in expected.iter().enumerate() {
            let frame = source.frame(n).unwrap();
            assert_eq!(frame.meta.number, n, "{name}");
            assert_eq!(adler32(&frame), crc, "{name}: frame {n}");
        }
    }
}

#[test]
fn r_11_frame_step_is_exact_in_both_directions() {
    let name = "h264_420p8_bframes.mp4";
    let expected = framecrc(name);
    // A small cache forces real seeks instead of cache hits when stepping back.
    let mut source =
        Source::open(&testdata(name), OpenOptions { cache_bytes: 1 << 20, ..options(name, HwDecode::Off) }).unwrap();
    let count = source.frame_count();

    for (n, &crc) in expected.iter().enumerate().rev() {
        assert_eq!(adler32(&source.frame(n).unwrap()), crc, "stepping back, frame {n}");
    }
    for (n, &crc) in expected.iter().enumerate() {
        assert_eq!(adler32(&source.frame(n).unwrap()), crc, "stepping forward, frame {n}");
    }
    // Jumps across GOPs, both ways.
    for n in [59, 0, 23, 24, 25, 47, 1, 36, 12] {
        assert_eq!(adler32(&source.frame(n).unwrap()), expected[n], "jump to frame {n}");
    }
    source.frame(count).unwrap_err();
}

#[test]
fn r_36_media_info_matches_ffprobe_streams() {
    for &name in CLIPS {
        let probe = ffprobe(name);
        let stream = &probe["streams"][0];
        let source = open(name);
        let v = &source.info().video;
        let ctx = |field: &str| format!("{name}: {field}");

        assert_eq!(v.codec, stream["codec_name"].as_str().unwrap(), "{}", ctx("codec"));
        assert_eq!(v.profile.as_deref(), stream["profile"].as_str(), "{}", ctx("profile"));
        if let Some(level) = stream["level"].as_i64().filter(|&l| l != -99) {
            assert_eq!(v.level.map(i64::from), Some(level), "{}", ctx("level"));
        }
        assert_eq!(i64::from(v.width), stream["width"].as_i64().unwrap(), "{}", ctx("width"));
        assert_eq!(i64::from(v.height), stream["height"].as_i64().unwrap(), "{}", ctx("height"));
        assert_eq!(v.pixel_format_name, stream["pix_fmt"].as_str().unwrap(), "{}", ctx("pix_fmt"));
        if let Some(sar) = stream["sample_aspect_ratio"].as_str() {
            let fmt = v.sample_aspect_ratio.map(|r| format!("{}:{}", r.num, r.den));
            assert_eq!(fmt.as_deref(), Some(sar), "{}", ctx("sar"));
            let dar = v.display_aspect_ratio.map(|r| format!("{}:{}", r.num, r.den));
            assert_eq!(dar.as_deref(), stream["display_aspect_ratio"].as_str(), "{}", ctx("dar"));
        }
        for (ours, key) in [
            (&v.color_names.range, "color_range"),
            (&v.color_names.matrix, "color_space"),
            (&v.color_names.primaries, "color_primaries"),
            (&v.color_names.transfer, "color_transfer"),
            (&v.color_names.chroma_location, "chroma_location"),
        ] {
            // ffprobe omits unset tags; FFmpeg names an unset chroma location "unspecified" and
            // the other unset tags "unknown".
            let unset = if key == "chroma_location" { "unspecified" } else { "unknown" };
            assert_eq!(ours, stream[key].as_str().unwrap_or(unset), "{}", ctx(key));
        }
        let rate = |r: Option<Rational>| r.map_or_else(|| "0/0".to_owned(), |r| format!("{}/{}", r.num, r.den));
        assert_eq!(rate(v.r_frame_rate), stream["r_frame_rate"].as_str().unwrap(), "{}", ctx("r_frame_rate"));
        assert_eq!(rate(v.avg_frame_rate), stream["avg_frame_rate"].as_str().unwrap(), "{}", ctx("avg_frame_rate"));
        assert_eq!(rate(Some(v.time_base)), stream["time_base"].as_str().unwrap(), "{}", ctx("time_base"));
        let frames = probe["frames"].as_array().unwrap().len();
        assert_eq!(v.frame_count, frames, "{}", ctx("frame count"));
        if let Some(nb) = stream["nb_frames"].as_str() {
            assert_eq!(v.frame_count.to_string(), nb, "{}", ctx("nb_frames"));
        }
        if let Some(bits) = stream["bits_per_raw_sample"].as_str() {
            assert_eq!(v.bit_depth.map(|b| b.to_string()).as_deref(), Some(bits), "{}", ctx("bit depth"));
        }
        let container = probe["format"]["format_name"].as_str().unwrap();
        assert_eq!(source.info().container, container, "{}", ctx("container"));
        assert!(v.decoder.hw.is_none(), "{}", ctx("forced software decoding"));
    }
}

#[test]
fn r_36_hdr_metadata_from_the_bitstream() {
    let name = "hevc_420p10_pq.mkv";
    let probe = ffprobe(name);
    let side_data = probe["frames"][0]["side_data_list"].as_array().unwrap();
    let find = |t: &str| side_data.iter().find(|sd| sd["side_data_type"] == t).unwrap();
    let mastering = find("Mastering display metadata");
    let light = find("Content light level metadata");

    let source = open(name);
    let hdr = &source.info().video.hdr;
    let md = hdr.mastering_display.expect("mastering display");
    let r = |x: Rational| format!("{}/{}", x.num, x.den);
    assert_eq!(r(md.primaries[0].0), mastering["red_x"].as_str().unwrap());
    assert_eq!(r(md.primaries[1].1), mastering["green_y"].as_str().unwrap());
    assert_eq!(r(md.white_point.0), mastering["white_point_x"].as_str().unwrap());
    assert_eq!(r(md.max_luminance), mastering["max_luminance"].as_str().unwrap());
    assert_eq!(r(md.min_luminance), mastering["min_luminance"].as_str().unwrap());
    let cll = hdr.content_light.expect("content light level");
    assert_eq!(i64::from(cll.max_cll), light["max_content"].as_i64().unwrap());
    assert_eq!(i64::from(cll.max_fall), light["max_average"].as_i64().unwrap());

    // The stream leaves primaries/transfer unset; the first frame carries them.
    let v = &source.info().video;
    assert_eq!(v.frame_color.transfer, nitpix_core::Transfer::Pq);
    assert_eq!(v.frame_color.primaries, nitpix_core::Primaries::Bt2020);
}

#[test]
fn r_37_frame_info_matches_ffprobe_frames() {
    for &name in CLIPS {
        let probe = ffprobe(name);
        let frames = probe["frames"].as_array().unwrap();
        let mut source = open(name);
        for (n, expected) in frames.iter().enumerate() {
            let meta = source.frame(n).unwrap().meta;
            let ctx = format!("{name}: frame {n}");
            assert_eq!(Some(meta.pts.value), expected["pts"].as_i64(), "{ctx}: pts");
            assert_eq!(meta.dts, expected["pkt_dts"].as_i64(), "{ctx}: dts");
            assert_eq!(meta.picture_type.to_string(), expected["pict_type"].as_str().unwrap(), "{ctx}: pict_type");
            assert_eq!(i64::from(meta.key_frame), expected["key_frame"].as_i64().unwrap(), "{ctx}: key_frame");
            let pkt_size = expected["pkt_size"].as_str().map(|s| s.parse::<u32>().unwrap());
            assert_eq!(meta.packet_size, pkt_size, "{ctx}: pkt_size");
            let side: Vec<&str> = expected["side_data_list"]
                .as_array()
                .map(|l| l.iter().map(|sd| sd["side_data_type"].as_str().unwrap()).collect())
                .unwrap_or_default();
            assert_eq!(meta.side_data, side, "{ctx}: side data");
        }
    }
}

#[test]
fn r_03_raw_video_needs_and_uses_its_parameters() {
    let source = open("raw_64x48_yuv420p10le_25.yuv");
    let v = &source.info().video;
    assert_eq!((v.width, v.height), (64, 48));
    assert_eq!(v.pixel_format, Some(PixelFormat::Yuv420P10));
    assert_eq!(v.frame_count, 10);

    let y4m = open("y4m_64x48_420p8_25.y4m");
    assert_eq!(y4m.info().video.pixel_format, Some(PixelFormat::Yuv420P8));
}

/// [HW] Hardware decoding is picked automatically where available and gives the same pixels.
/// Run with `NITPIX_EXPECT_HW_DECODE=1` on a machine with VAAPI, NVDEC or D3D12VA/D3D11VA.
#[test]
fn r_13_hardware_decode_when_available() {
    if std::env::var_os("NITPIX_EXPECT_HW_DECODE").is_none_or(|v| v != "1") {
        return;
    }
    let name = "h264_420p8_bframes.mp4";
    let mut hw = Source::open(&testdata(name), options(name, HwDecode::Auto)).unwrap();
    let api = hw.info().video.decoder.hw.expect("hardware decoding should be active");
    println!("hardware decoder: {api}");
    let mut sw = open(name);
    for n in [0, 1, 30, 59, 5] {
        let (h, s) = (hw.frame(n).unwrap(), sw.frame(n).unwrap());
        assert_eq!(samples(&h), samples(&s), "frame {n} differs between {api} and software");
    }
}

/// Every sample as (plane-agnostic) Y, U, V arrays, so NV12/P010 and planar output compare.
fn samples(frame: &DecodedFrame) -> [Vec<u16>; 3] {
    let f = &frame.frame;
    let planes = f.cpu_planes().unwrap();
    let wide = f.format.sample_bytes() == 2;
    let read = |data: &[u8]| -> Vec<u16> {
        if wide {
            data.as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c)).collect()
        } else {
            data.iter().map(|&b| u16::from(b)).collect()
        }
    };
    let shift = if f.format == PixelFormat::P010 { 6 } else { 0 };
    let y: Vec<u16> = read(planes[0].data()).into_iter().map(|s| s >> shift).collect();
    if planes.len() == 2 {
        let uv: Vec<u16> = read(planes[1].data()).into_iter().map(|s| s >> shift).collect();
        let u = uv.iter().step_by(2).copied().collect();
        let v = uv.iter().skip(1).step_by(2).copied().collect();
        [y, u, v]
    } else {
        [y, read(planes[1].data()), read(planes[2].data())]
    }
}
