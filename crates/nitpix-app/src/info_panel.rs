//! Media info (R-36) and frame info (R-37) for the open source.

use eframe::egui;
use nitpix_core::{ChromaLocation, ColorInfo, ColorRange, Matrix, Primaries, Rational, Transfer};
use nitpix_media::{FrameMeta, MediaInfo};

use crate::viewer::Shown;

pub fn media(ui: &mut egui::Ui, info: &MediaInfo) {
    let v = &info.video;
    grid(ui, "media", |row| {
        row("File", info.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        row("Size", info.file_size.map(bytes).unwrap_or_else(unknown));
        row("Container", format!("{} ({})", info.container_long, info.container));
        row("Codec", format!("{} ({})", v.codec_long, v.codec));
        row("Profile", v.profile.clone().unwrap_or_else(unknown));
        row("Level", v.level.map(|l| l.to_string()).unwrap_or_else(unknown));
        row("Resolution", format!("{} × {}", v.width, v.height));
        row("SAR / DAR", format!("{} / {}", ratio(v.sample_aspect_ratio), ratio(v.display_aspect_ratio)));
        row("Pixel format", v.pixel_format_name.clone());
        row("Bit depth", v.bit_depth.map(|b| format!("{b} bit")).unwrap_or_else(unknown));
        row("Chroma", v.chroma_subsampling.clone().unwrap_or_else(|| "none".into()));
        row("Chroma siting", v.color_names.chroma_location.clone());
        row(
            "Primaries",
            tag(&v.color_names.primaries, primaries(v.color.primaries), primaries(v.frame_color.primaries)),
        );
        row("Transfer", tag(&v.color_names.transfer, transfer(v.color.transfer), transfer(v.frame_color.transfer)));
        row("Matrix", tag(&v.color_names.matrix, matrix(v.color.matrix), matrix(v.frame_color.matrix)));
        row("Range", tag(&v.color_names.range, range(v.color.range), range(v.frame_color.range)));
        row(
            "Mastering display",
            v.hdr.mastering_display.map_or_else(
                || "none".into(),
                |m| format!("{:.4}–{:.0} cd/m²", m.min_luminance.as_f64(), m.max_luminance.as_f64()),
            ),
        );
        row(
            "MaxCLL / MaxFALL",
            v.hdr.content_light.map_or_else(|| "none".into(), |c| format!("{} / {} cd/m²", c.max_cll, c.max_fall)),
        );
        row("HDR10+ / Dolby Vision", format!("{} / {}", yes_no(v.hdr.hdr10_plus), yes_no(v.hdr.dolby_vision)));
        row(
            "Frame rate",
            v.avg_frame_rate.map(|r| format!("{:.3} fps ({})", r.as_f64(), fraction(r))).unwrap_or_else(unknown),
        );
        row("Frames", v.frame_count.to_string());
        row("Duration", info.duration_secs.or(v.duration_secs).map(timecode).unwrap_or_else(unknown));
        row(
            "Bit rate",
            info.bit_rate.or(v.bit_rate).map(|b| format!("{:.0} kb/s", b as f64 / 1000.0)).unwrap_or_else(unknown),
        );
        row("Decoder", v.decoder.describe());
    });
}

pub fn frame(ui: &mut egui::Ui, shown: &Shown) {
    let m: &FrameMeta = &shown.frame.meta;
    grid(ui, "frame", |row| {
        row("Frame", m.number.to_string());
        row("PTS", format!("{} ({})", m.pts.value, timecode(m.pts.as_secs_f64())));
        row("DTS", m.dts.map(|d| d.to_string()).unwrap_or_else(unknown));
        row("Picture type", m.picture_type.to_string());
        row("Keyframe", yes_no(m.key_frame));
        row("Packet size", m.packet_size.map(|s| format!("{s} B")).unwrap_or_else(unknown));
        row("Color", color(&m.color));
        row("Display conversion", shown.display.conversion.describe());
        row("Side data", if m.side_data.is_empty() { "none".into() } else { m.side_data.join(", ") });
    });
}

/// Key/value rows: keys in a fixed-width column, values wrapping in the remaining width.
fn grid(ui: &mut egui::Ui, id: &str, add_rows: impl FnOnce(&mut dyn FnMut(&str, String))) {
    const KEY_WIDTH: f32 = 120.0;
    ui.push_id(id, |ui| {
        add_rows(&mut |key: &str, value: String| {
            ui.horizontal_top(|ui| {
                let size = egui::vec2(KEY_WIDTH, ui.spacing().interact_size.y);
                ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::TOP), |ui| {
                    ui.set_min_width(KEY_WIDTH);
                    ui.add(egui::Label::new(egui::RichText::new(key).weak()).truncate());
                });
                ui.add(egui::Label::new(value).wrap());
            });
        });
    });
}

/// The stream-level tag (FFmpeg's name), or the first frame's value when the stream leaves it
/// unset (D-45).
fn tag(stream_name: &str, stream: Option<&str>, frame: Option<&str>) -> String {
    match (stream, frame) {
        (None, Some(frame)) => format!("{frame} (from first frame)"),
        _ => stream_name.to_owned(),
    }
}

fn color(c: &ColorInfo) -> String {
    let name = |n: Option<&str>| n.unwrap_or("unset").to_owned();
    let mut text = format!(
        "{} / {} / {} / {}",
        name(primaries(c.primaries)),
        name(transfer(c.transfer)),
        name(matrix(c.matrix)),
        name(range(c.range))
    );
    if c.chroma_location != ChromaLocation::Unspecified {
        text += &format!(", chroma {:?}", c.chroma_location).to_lowercase();
    }
    text
}

// Names close to FFmpeg's, so stream and frame values read the same. `None` for unset.

fn primaries(p: Primaries) -> Option<&'static str> {
    Some(match p {
        Primaries::Unspecified => return None,
        Primaries::Bt709 => "bt709",
        Primaries::Bt601_625 => "bt470bg",
        Primaries::Bt601_525 => "smpte170m",
        Primaries::Bt2020 => "bt2020",
        Primaries::DciP3 => "smpte431 (DCI-P3)",
        Primaries::DisplayP3 => "smpte432 (Display P3)",
    })
}

fn transfer(t: Transfer) -> Option<&'static str> {
    Some(match t {
        Transfer::Unspecified => return None,
        Transfer::Bt709 => "bt709",
        Transfer::Srgb => "iec61966-2-1 (sRGB)",
        Transfer::Pq => "smpte2084 (PQ)",
        Transfer::Hlg => "arib-std-b67 (HLG)",
        Transfer::Linear => "linear",
        Transfer::Gamma22 => "gamma22",
    })
}

fn matrix(m: Matrix) -> Option<&'static str> {
    Some(match m {
        Matrix::Unspecified => return None,
        Matrix::Identity => "gbr (RGB)",
        Matrix::Bt709 => "bt709",
        Matrix::Bt601 => "smpte170m (BT.601)",
        Matrix::Bt2020Ncl => "bt2020nc",
        Matrix::Bt2020Cl => "bt2020c",
    })
}

fn range(r: ColorRange) -> Option<&'static str> {
    Some(match r {
        ColorRange::Unspecified => return None,
        ColorRange::Limited => "tv (limited)",
        ColorRange::Full => "pc (full)",
    })
}

fn ratio(r: Option<Rational>) -> String {
    r.map_or_else(unknown, |r| format!("{}:{}", r.num, r.den))
}

fn fraction(r: Rational) -> String {
    format!("{}/{}", r.num, r.den)
}

fn timecode(secs: f64) -> String {
    let ms = (secs * 1000.0).round() as i64;
    format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

fn bytes(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.2} GiB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.2} MiB", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.1} KiB", n as f64 / 1024.0),
        n => format!("{n} B"),
    }
}

fn yes_no(b: bool) -> String {
    if b { "yes" } else { "no" }.into()
}

fn unknown() -> String {
    "–".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timecodes() {
        assert_eq!(timecode(0.0), "00:00:00.000");
        assert_eq!(timecode(3661.5), "01:01:01.500");
    }

    #[test]
    fn byte_sizes() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(44_586), "43.5 KiB");
    }
}
