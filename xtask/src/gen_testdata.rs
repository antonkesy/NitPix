//! `cargo xtask gen-testdata`: regenerate the test corpus in `testdata/`.
//!
//! - Clips are encoded with the system `ffmpeg` (or `NITPIX_GEN_FFMPEG`), which needs libx264,
//!   libx265 and libsvtav1: the pinned LGPL build has no x264/x265.
//! - For each clip, the pinned FFmpeg build (the decoder NitPix uses) writes the expected results
//!   tests compare against:
//!   - `<clip>.ffprobe.json`: `ffprobe -show_streams -show_frames` (R-36, R-37);
//!   - `<clip>.framecrc`: Adler-32 of every decoded frame in its native pixel format (seek tests).
//! - Metric pairs (M4): a corpus clip re-encoded at low quality, plus the pinned FFmpeg's
//!   per-frame psnr, ssim, libvmaf (VMAF with each model, `float_ms_ssim`, CAMBI) and xpsnr results
//!   for the pair (N-05, R-52). `--metric-references` recomputes only those results, from the
//!   committed pairs, without an encoder.
//!
//! Every file is small, and the corpus is committed so tests and CI never need an encoder.
//! `testdata/README.md` lists what each clip is for.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::ffmpeg::{Platform, fetch};
use crate::tools::{require, run as run_cmd, workspace_root};

/// Shared source: FFmpeg's moving test pattern, small enough to keep files tiny.
const SIZE: &str = "320x180";

struct Clip {
    name: &'static str,
    /// Output options after the `-i` input.
    args: &'static [&'static str],
    rate: u32,
    frames: u32,
    size: &'static str,
    /// Demuxer options when reading the file back (raw video has no header).
    input_args: &'static [&'static str],
}

const CLIPS: &[Clip] = &[
    // R-02/R-11: B-frames, closed GOP of 24 frames, so frame stepping crosses keyframes.
    Clip {
        name: "h264_420p8_bframes.mp4",
        args: &[
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-preset",
            "medium",
            "-crf",
            "30",
            "-x264-params",
            "keyint=24:min-keyint=24:scenecut=0:bframes=3:b-adapt=0:b-pyramid=normal:\
             colorprim=bt709:transfer=bt709:colormatrix=bt709:range=tv",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-colorspace",
            "bt709",
            "-color_range",
            "tv",
        ],
        rate: 24,
        frames: 60,
        size: SIZE,
        input_args: &[],
    },
    Clip {
        name: "h264_422p8.mkv",
        args: &["-c:v", "libx264", "-pix_fmt", "yuv422p", "-crf", "30", "-g", "12"],
        rate: 25,
        frames: 12,
        size: SIZE,
        input_args: &[],
    },
    Clip {
        name: "h264_444p10.mkv",
        args: &["-c:v", "libx264", "-pix_fmt", "yuv444p10le", "-crf", "30", "-g", "12"],
        rate: 25,
        frames: 12,
        size: SIZE,
        input_args: &[],
    },
    // R-36 HDR metadata: PQ, BT.2020, mastering display and content light level.
    Clip {
        name: "hevc_420p10_pq.mkv",
        args: &[
            "-c:v",
            "libx265",
            "-pix_fmt",
            "yuv420p10le",
            "-x265-params",
            "log-level=error:keyint=15:min-keyint=15:bframes=2:hdr10=1:\
             master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,50):\
             max-cll=1000,400:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:range=limited",
            "-crf",
            "30",
            "-color_primaries",
            "bt2020",
            "-color_trc",
            "smpte2084",
            "-colorspace",
            "bt2020nc",
            "-color_range",
            "tv",
        ],
        rate: 30,
        frames: 30,
        size: SIZE,
        input_args: &[],
    },
    Clip {
        name: "hevc_422p10.mkv",
        args: &[
            "-c:v",
            "libx265",
            "-pix_fmt",
            "yuv422p10le",
            "-x265-params",
            "log-level=error:keyint=12",
            "-crf",
            "30",
        ],
        rate: 25,
        frames: 12,
        size: SIZE,
        input_args: &[],
    },
    Clip {
        name: "hevc_444p12.mkv",
        args: &[
            "-c:v",
            "libx265",
            "-pix_fmt",
            "yuv444p12le",
            "-x265-params",
            "log-level=error:keyint=12",
            "-crf",
            "30",
        ],
        rate: 25,
        frames: 12,
        size: SIZE,
        input_args: &[],
    },
    Clip {
        name: "av1_420p8.mp4",
        args: &["-c:v", "libsvtav1", "-pix_fmt", "yuv420p", "-crf", "45", "-g", "24", "-svtav1-params", "log-level=1"],
        rate: 24,
        frames: 24,
        size: SIZE,
        input_args: &[],
    },
    Clip {
        name: "av1_420p10.mkv",
        args: &[
            "-c:v",
            "libsvtav1",
            "-pix_fmt",
            "yuv420p10le",
            "-crf",
            "45",
            "-g",
            "24",
            "-svtav1-params",
            "log-level=1",
        ],
        rate: 24,
        frames: 24,
        size: SIZE,
        input_args: &[],
    },
    // R-12: the same 2 s of content at 24 and 30 fps, for timestamp alignment.
    Clip {
        name: "sync_24fps.mp4",
        args: &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "30", "-g", "24", "-bf", "2"],
        rate: 24,
        frames: 48,
        size: SIZE,
        input_args: &[],
    },
    Clip {
        name: "sync_30fps.mp4",
        args: &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "30", "-g", "30", "-bf", "2"],
        rate: 30,
        frames: 60,
        size: SIZE,
        input_args: &[],
    },
    // R-40: twice the resolution of the other 24 fps clips, for different-size comparison.
    Clip {
        name: "h264_420p8_640x360.mp4",
        args: &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "30", "-g", "24"],
        rate: 24,
        frames: 24,
        size: "640x360",
        input_args: &[],
    },
    // R-03: headerless raw video; size, format and rate are in the name and given when opening.
    Clip {
        name: "raw_64x48_yuv420p10le_25.yuv",
        args: &["-f", "rawvideo", "-pix_fmt", "yuv420p10le"],
        rate: 25,
        frames: 10,
        size: "64x48",
        input_args: &["-f", "rawvideo", "-video_size", "64x48", "-pixel_format", "yuv420p10le", "-framerate", "25"],
    },
    Clip {
        name: "y4m_64x48_420p8_25.y4m",
        args: &["-pix_fmt", "yuv420p"],
        rate: 25,
        frames: 10,
        size: "64x48",
        input_args: &[],
    },
];

/// Still images for R-01: (file, ffmpeg filter + encoder options, pixel format of the raw
/// reference dump). Each is a 64×48 image with distinctive values in every channel; the dump is
/// the pinned FFmpeg's decode, little-endian, planes as FFmpeg lays them out.
const STILLS: &[(&str, &str, &[&str], &str)] = &[
    (
        "png_rgba8.png",
        "format=rgba,geq=r='X*4':g='Y*5':b='(X+Y)*2':a='255-X*3'",
        &["-c:v", "png", "-pix_fmt", "rgba"],
        "rgba",
    ),
    (
        "png_rgba16.png",
        "format=rgba64le,geq=r='X*1000+7':g='Y*1300+3':b='(X+Y)*500':a='65535-X*900'",
        &["-c:v", "png", "-pix_fmt", "rgba64be"],
        "rgba64le",
    ),
    ("png_gray16.png", "format=gray16le,geq=lum='X*1000+Y*7'", &["-c:v", "png", "-pix_fmt", "gray16be"], "gray16le"),
    (
        "tiff_rgb16.tif",
        "format=rgb48le,geq=r='X*900':g='Y*1200+5':b='(X*Y)*20'",
        &["-c:v", "tiff", "-pix_fmt", "rgb48le"],
        "rgb48le",
    ),
    (
        "exr_rgba32f.exr",
        // Float expressions: values in 0..1 with alpha below 1, red up to 1.26 to exercise clamping.
        "format=gbrapf32le,geq=r='X/50':g='Y/48':b='(X+Y)/112':a='1-X/80'",
        &["-c:v", "exr", "-pix_fmt", "gbrapf32le"],
        "gbrapf32le",
    ),
    ("jpeg_420.jpg", "format=yuvj420p", &["-c:v", "mjpeg", "-pix_fmt", "yuvj420p", "-q:v", "3"], "yuvj420p"),
    (
        "avif_420p10.avif",
        "format=yuv420p10le",
        &["-c:v", "libaom-av1", "-still-picture", "1", "-crf", "20", "-pix_fmt", "yuv420p10le"],
        "yuv420p10le",
    ),
];

fn stills(encoder: &str, pinned: &Path, out: &Path) -> Result<()> {
    for (name, filter, args, raw_format) in STILLS {
        println!("==> {name}");
        let path = out.join(name);
        run_cmd(
            Command::new(encoder)
                .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=64x48:rate=1"])
                .args(["-frames:v", "1", "-map_metadata", "-1", "-fflags", "+bitexact", "-vf", filter])
                .args(*args)
                .arg(&path),
        )?;
        run_cmd(
            Command::new(pinned.join("ffmpeg"))
                .args(["-hide_banner", "-loglevel", "error", "-y", "-bitexact", "-i"])
                .arg(&path)
                .args(["-frames:v", "1", "-c:v", "rawvideo", "-pix_fmt", raw_format, "-f", "rawvideo"])
                .arg(path.with_file_name(format!("{name}.raw"))),
        )?;
    }
    Ok(())
}

pub(crate) fn run(args: &[String]) -> Result<()> {
    let metrics_only = match args {
        [] => false,
        [flag] if flag == "--metrics" => true,
        [flag] if flag == "--metric-references" => {
            let pinned = fetch(Platform::host(), true)?.join("bin");
            let out = workspace_root().join("testdata");
            for (reference, distorted, _) in METRIC_PAIRS {
                println!("==> {distorted}");
                metric_references(&pinned, &out, &out.join(reference), &out.join(distorted))?;
            }
            return Ok(());
        }
        _ => bail!("gen-testdata takes no arguments except --metrics or --metric-references"),
    };
    if cfg!(windows) {
        bail!("gen-testdata runs on Linux (the corpus is committed, so Windows never needs it)");
    }
    let encoder = std::env::var("NITPIX_GEN_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
    require(&encoder, "install FFmpeg with libx264, libx265 and libsvtav1, or set NITPIX_GEN_FFMPEG")?;
    let pinned = fetch(Platform::host(), true)?.join("bin");
    let out = workspace_root().join("testdata");
    std::fs::create_dir_all(&out)?;

    if metrics_only {
        return metric_pairs(&encoder, &pinned, &out);
    }
    for clip in CLIPS {
        println!("==> {}", clip.name);
        let path = out.join(clip.name);
        run_cmd(
            Command::new(&encoder)
                .env("SVT_LOG", "1")
                .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
                .arg(format!(
                    "testsrc2=size={}:rate={}:duration={}",
                    clip.size,
                    clip.rate,
                    f64::from(clip.frames) / f64::from(clip.rate)
                ))
                .args(["-frames:v", &clip.frames.to_string(), "-map_metadata", "-1", "-fflags", "+bitexact"])
                .args(clip.args)
                .arg(&path),
        )?;
        probe(&pinned, clip, &path)?;
        framecrc(&pinned, clip, &path)?;
        if FRAME_DUMPS.contains(&clip.name) {
            dump_frame(&pinned, clip, &path)?;
        }
    }
    stills(&encoder, &pinned, &out)?;
    metric_pairs(&encoder, &pinned, &out)?;
    println!("==> testdata regenerated in {}", out.display());
    Ok(())
}

/// Clips whose decoded frame `DUMP_FRAME` is stored raw, for the inspector test (R-10): 8 and
/// 10 bit.
const FRAME_DUMPS: &[&str] = &["h264_420p8_bframes.mp4", "hevc_420p10_pq.mkv"];
const DUMP_FRAME: u32 = 5;

/// Decoded frame `DUMP_FRAME` in its native pixel format, planes tightly packed:
/// `<clip>.frame5.raw`.
fn dump_frame(bin: &Path, clip: &Clip, path: &Path) -> Result<()> {
    let out = path.with_file_name(format!("{}.frame{DUMP_FRAME}.raw", clip.name));
    run_cmd(
        Command::new(bin.join("ffmpeg"))
            .args(["-hide_banner", "-loglevel", "error", "-y", "-bitexact"])
            .args(clip.input_args)
            .arg("-i")
            .arg(path)
            .args(["-map", "0:v:0", "-vf", &format!("select=eq(n\\,{DUMP_FRAME})"), "-frames:v", "1"])
            .args(["-fps_mode", "passthrough", "-c:v", "rawvideo", "-f", "rawvideo"])
            .arg(&out),
    )
}

fn probe(bin: &Path, clip: &Clip, path: &Path) -> Result<()> {
    let output = Command::new(bin.join("ffprobe"))
        .args(["-v", "error", "-select_streams", "v:0", "-show_streams", "-show_frames", "-show_format", "-of", "json"])
        .args(clip.input_args)
        .arg(path)
        .output()
        .context("running the pinned ffprobe")?;
    if !output.status.success() {
        bail!("ffprobe failed on {}: {}", clip.name, String::from_utf8_lossy(&output.stderr));
    }
    std::fs::write(path.with_file_name(format!("{}.ffprobe.json", clip.name)), output.stdout)?;
    Ok(())
}

fn framecrc(bin: &Path, clip: &Clip, path: &Path) -> Result<()> {
    // rawvideo output keeps each frame's native pixel format; passthrough keeps every frame.
    let output = Command::new(bin.join("ffmpeg"))
        .args(["-hide_banner", "-loglevel", "error", "-bitexact"])
        .args(clip.input_args)
        .arg("-i")
        .arg(path)
        .args(["-map", "0:v:0", "-c:v", "rawvideo", "-fps_mode", "passthrough", "-f", "framecrc", "-"])
        .output()
        .context("running the pinned ffmpeg")?;
    if !output.status.success() {
        bail!("framecrc failed on {}: {}", clip.name, String::from_utf8_lossy(&output.stderr));
    }
    std::fs::write(path.with_file_name(format!("{}.framecrc", clip.name)), output.stdout)?;
    Ok(())
}

/// Metric pairs (N-05): (reference clip from `CLIPS`, distorted clip, encoder options). The
/// distorted clip re-encodes the decoded reference, so both have the same frames and timestamps.
const METRIC_PAIRS: &[(&str, &str, &[&str])] = &[
    (
        "h264_420p8_bframes.mp4",
        "metric_h264_420p8_crf40.mp4",
        &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "40"],
    ),
    (
        "hevc_420p10_pq.mkv",
        "metric_hevc_420p10_crf36.mkv",
        &["-c:v", "libx265", "-pix_fmt", "yuv420p10le", "-crf", "36", "-x265-params", "log-level=error"],
    ),
    ("h264_444p10.mkv", "metric_h264_444p10_crf40.mkv", &["-c:v", "libx264", "-pix_fmt", "yuv444p10le", "-crf", "40"]),
];

/// For each pair: the distorted clip, and FFmpeg's results with the distorted clip as the first
/// input and the reference as the second:
/// - `<distorted>.psnr.txt` and `<distorted>.ssim.txt`: per-frame `lavfi.*` metadata as printed
///   by the `metadata` filter;
/// - `<distorted>.vmaf.json`: libvmaf's JSON log (VMAF with the default model, `float_ms_ssim`);
/// - `<distorted>.vmaf_neg.json`, `.vmaf_4k.json`: the NEG model with CAMBI, and the 4K model;
/// - `<distorted>.xpsnr.txt`: per-frame `lavfi.xpsnr.*` metadata.
fn metric_pairs(encoder: &str, pinned: &Path, out: &Path) -> Result<()> {
    for (reference, distorted, args) in METRIC_PAIRS {
        println!("==> {distorted}");
        let (reference, distorted) = (out.join(reference), out.join(distorted));
        run_cmd(
            Command::new(encoder)
                .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(&reference)
                .args(["-map_metadata", "-1", "-fflags", "+bitexact"])
                .args(*args)
                .arg(&distorted),
        )?;
        metric_references(pinned, out, &reference, &distorted)?;
    }
    Ok(())
}

/// The pinned FFmpeg's results for one pair (see [`metric_pairs`]).
fn metric_references(pinned: &Path, out: &Path, reference: &Path, distorted: &Path) -> Result<()> {
    let name = distorted.file_name().context("pair without a file name")?.to_string_lossy().into_owned();
    let compare = |filter: String| {
        run_cmd(
            Command::new(pinned.join("ffmpeg"))
                .current_dir(out)
                .args(["-hide_banner", "-loglevel", "error", "-i"])
                .arg(distorted)
                .arg("-i")
                .arg(reference)
                .args(["-lavfi", &format!("[0:v][1:v]{filter}"), "-f", "null", "-"]),
        )
    };
    compare(format!("psnr,metadata=mode=print:file={name}.psnr.txt"))?;
    compare(format!("ssim,metadata=mode=print:file={name}.ssim.txt"))?;
    compare(format!("libvmaf=log_fmt=json:log_path={name}.vmaf.json:feature=name=float_ms_ssim"))?;
    compare(format!(
        "libvmaf=log_fmt=json:log_path={name}.vmaf_neg.json:model=version=vmaf_v0.6.1neg:feature=name=cambi"
    ))?;
    compare(format!("libvmaf=log_fmt=json:log_path={name}.vmaf_4k.json:model=version=vmaf_4k_v0.6.1"))?;
    compare(format!("xpsnr,metadata=mode=print:file={name}.xpsnr.txt"))?;
    Ok(())
}
