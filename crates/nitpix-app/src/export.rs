//! Export (R-22): the metrics per frame as CSV or JSON, and a PNG of the views as shown.
//!
//! PSNR of identical frames is +∞: CSV writes `inf`, JSON the string `"inf"` (D-25). Values that
//! weren't computed are empty (CSV) or `null` (JSON).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use eframe::egui;
use serde_json::{Value, json};

use crate::metrics::{Kind, Metrics, SlotMetrics, WORST};
use crate::numeric::round_clamped;
use crate::session::Session;

/// What the exports say about the sources: from the app's session, or the command line (R-53).
pub(crate) struct ExportSources {
    /// The reference's slot.
    pub reference: usize,
    /// Per slot, its file.
    pub files: Vec<PathBuf>,
    /// The reference's frame start times on the timeline, in seconds.
    pub times: Vec<f64>,
}

impl ExportSources {
    pub(crate) fn of(session: &Session) -> Self {
        let times = session
            .reference()
            .and_then(|s| s.timing.as_ref())
            .map_or_else(Vec::new, |t| (0..t.len()).map(|n| t.time_of(n)).collect());
        Self { reference: session.reference, files: session.slots.iter().map(|s| s.path.clone()).collect(), times }
    }

    fn file(&self, slot: usize) -> Option<String> {
        self.files.get(slot).map(|p| p.display().to_string())
    }
}

/// A number for CSV: `inf` for infinity, empty when missing.
fn csv_number(v: Option<f64>) -> String {
    match v {
        Some(v) if v.is_infinite() => "inf".into(),
        Some(v) => format!("{v}"),
        None => String::new(),
    }
}

/// A number for JSON: the string `"inf"` for infinity, `null` when missing.
fn json_number(v: Option<f64>) -> Value {
    match v {
        Some(v) if v.is_infinite() => Value::String("inf".into()),
        Some(v) => json!(v),
        None => Value::Null,
    }
}

/// Quotes a CSV field if it needs it.
fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_owned() }
}

/// The component names of the compared frames (Y, U, V or R, G, B), from the first result.
fn component_names(metrics: &Metrics) -> Vec<&'static str> {
    metrics
        .results
        .iter()
        .flat_map(|m| m.frames.iter().flatten())
        .next()
        .map(|f| f.psnr.components.iter().map(|c| c.name).collect())
        .unwrap_or_default()
}

/// The compared sources: (slot, results), without the reference.
fn compared<'a>(metrics: &'a Metrics, sources: &ExportSources) -> impl Iterator<Item = (usize, &'a SlotMetrics)> {
    let reference = sources.reference;
    metrics.results.iter().enumerate().filter(move |(i, _)| *i != reference)
}

fn time_of(sources: &ExportSources, n: usize) -> Option<f64> {
    sources.times.get(n).copied()
}

/// One row per reference frame and compared source.
pub(crate) fn metrics_csv(metrics: &Metrics, sources: &ExportSources) -> String {
    let names = component_names(metrics);
    let mut out = String::from("frame,time_s,source,file");
    for n in &names {
        let _ = write!(out, ",psnr_{n},mse_{n}");
    }
    out += ",psnr_avg,mse_avg";
    for n in &names {
        let _ = write!(out, ",ssim_{n}");
    }
    out += ",ssim_all,ms_ssim,flip,delta_e,vmaf,cambi,xpsnr_y,xpsnr_u,xpsnr_v\n";
    for (slot, m) in compared(metrics, sources) {
        let file = sources.file(slot).unwrap_or_default();
        for n in 0..m.frames.len() {
            let f = m.frames[n].as_ref();
            let vmaf = Kind::Vmaf.value(m, n);
            let xpsnr = xpsnr_planes(m, n);
            if f.is_none() && vmaf.is_none() && xpsnr.is_none() {
                continue;
            }
            let mut row = format!("{n},{},{},{}", csv_number(time_of(sources, n)), slot + 1, csv_field(&file));
            for i in 0..names.len() {
                let c = f.and_then(|f| f.psnr.components.get(i));
                let _ = write!(row, ",{},{}", csv_number(f.map(|f| f.psnr.psnr(i))), csv_number(c.map(|c| c.mse)));
            }
            let _ = write!(
                row,
                ",{},{}",
                csv_number(f.map(|f| f.psnr.psnr_avg())),
                csv_number(f.map(|f| f.psnr.mse_avg()))
            );
            for i in 0..names.len() {
                let _ = write!(row, ",{}", csv_number(f.and_then(|f| f.ssim.components.get(i)).map(|c| c.ssim)));
            }
            let _ = write!(
                row,
                ",{},{},{},{},{},{}",
                csv_number(f.map(|f| f.ssim.all())),
                csv_number(f.and_then(|f| f.ms_ssim)),
                csv_number(f.and_then(|f| f.flip)),
                csv_number(Kind::DeltaE.value(m, n)),
                csv_number(vmaf),
                csv_number(Kind::Cambi.value(m, n)),
            );
            for i in 0..3 {
                let _ = write!(row, ",{}", csv_number(xpsnr.map(|x| x[i])));
            }
            row.push('\n');
            out += &row;
        }
    }
    out
}

/// A frame's XPSNR per plane, once the run is done.
fn xpsnr_planes(m: &SlotMetrics, n: usize) -> Option<[f64; 3]> {
    m.xpsnr.as_ref()?.as_ref().ok()?.get(n).map(|f| f.planes)
}

/// Per compared source: averages (D-24), the worst frames per metric (R-50) and every frame's
/// values.
pub(crate) fn metrics_json(metrics: &Metrics, sources: &ExportSources) -> Value {
    let named = |names: &[&str], values: Vec<Option<f64>>, total: (&str, Option<f64>)| {
        let mut map = serde_json::Map::new();
        for (n, v) in names.iter().zip(values) {
            map.insert((*n).to_owned(), json_number(v));
        }
        map.insert(total.0.to_owned(), json_number(total.1));
        Value::Object(map)
    };
    let results: Vec<Value> = compared(metrics, sources)
        .map(|(slot, m)| {
            let summary: serde_json::Map<String, Value> = Kind::ALL
                .iter()
                .map(|k| (k.key().to_owned(), json_number(k.summary(m).map(|s| s.0))))
                .collect();
            let frames: Vec<Value> = (0..m.frames.len())
                .filter_map(|n| {
                    let vmaf = Kind::Vmaf.value(m, n);
                    let xpsnr = xpsnr_planes(m, n);
                    let f = m.frames[n].as_ref();
                    if f.is_none() && vmaf.is_none() && xpsnr.is_none() {
                        return None;
                    }
                    let names: Vec<&str> = f.map(|f| f.psnr.components.iter().map(|c| c.name).collect()).unwrap_or_default();
                    Some(json!({
                        "frame": n,
                        "time_s": json_number(time_of(sources, n)),
                        "psnr": f.map(|f| named(&names, (0..names.len()).map(|i| Some(f.psnr.psnr(i))).collect(), ("avg", Some(f.psnr.psnr_avg())))),
                        "mse": f.map(|f| named(&names, f.psnr.components.iter().map(|c| Some(c.mse)).collect(), ("avg", Some(f.psnr.mse_avg())))),
                        "ssim": f.map(|f| named(&names, f.ssim.components.iter().map(|c| Some(c.ssim)).collect(), ("All", Some(f.ssim.all())))),
                        "ms_ssim": json_number(f.and_then(|f| f.ms_ssim)),
                        "flip": json_number(f.and_then(|f| f.flip)),
                        "delta_e": json_number(Kind::DeltaE.value(m, n)),
                        "vmaf": json_number(vmaf),
                        "cambi": json_number(Kind::Cambi.value(m, n)),
                        "xpsnr": xpsnr.map(|x| json!({ "Y": json_number(Some(x[0])), "U": json_number(Some(x[1])), "V": json_number(Some(x[2])) })),
                    }))
                })
                .collect();
            let worst: serde_json::Map<String, Value> = Kind::ALL
                .iter()
                .map(|k| {
                    let frames = k.worst(m, WORST).into_iter().map(|(n, v)| json!({ "frame": n, "value": json_number(Some(v)) }));
                    (k.key().to_owned(), Value::Array(frames.collect()))
                })
                .collect();
            json!({
                "source": slot + 1,
                "file": sources.file(slot),
                "error": m.error,
                "average": summary,
                "worst": worst,
                "frames": frames,
            })
        })
        .collect();
    json!({
        "reference": {
            "source": sources.reference + 1,
            "file": sources.file(sources.reference),
        },
        "region": metrics.roi.map(|r| json!({ "x": r.x, "y": r.y, "width": r.w, "height": r.h })),
        "frames_done": metrics.done,
        "frames_total": metrics.total,
        "sources": results,
    })
}

/// Writes the metrics as CSV or JSON, by the file extension.
pub(crate) fn save_metrics(metrics: &Metrics, sources: &ExportSources, path: &Path) -> Result<()> {
    let text = match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("csv") => metrics_csv(metrics, sources),
        Some("json") => serde_json::to_string_pretty(&metrics_json(metrics, sources))? + "\n",
        _ => bail!("metrics are exported as .csv or .json"),
    };
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
}

/// Saves the part of a window screenshot inside `rect` (in physical pixels) as PNG.
pub(crate) fn save_png(image: &egui::ColorImage, rect: egui::Rect, path: &Path) -> Result<()> {
    let [w, h] = image.size;
    let x0 = round_clamped(f64::from(rect.min.x), w);
    let y0 = round_clamped(f64::from(rect.min.y), h);
    let x1 = round_clamped(f64::from(rect.max.x), w);
    let y1 = round_clamped(f64::from(rect.max.y), h);
    if x1 <= x0 || y1 <= y0 {
        bail!("nothing to save: the views are empty");
    }
    let size = |n: usize| u32::try_from(n).context("the screenshot is too large");
    let mut out = image::RgbaImage::new(size(x1 - x0)?, size(y1 - y0)?);
    for (y, row) in (0u32..).zip(y0..y1) {
        for (x, col) in (0u32..).zip(x0..x1) {
            let c = image.pixels[row * w + col];
            out.put_pixel(x, y, image::Rgba([c.r(), c.g(), c.b(), 255]));
        }
    }
    out.save_with_format(path, image::ImageFormat::Png).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_22_csv_and_json_numbers() {
        assert_eq!(csv_number(Some(f64::INFINITY)), "inf");
        assert_eq!(csv_number(None), "");
        assert_eq!(csv_number(Some(30.5)), "30.5");
        assert_eq!(json_number(Some(f64::INFINITY)), json!("inf"));
        assert_eq!(json_number(None), Value::Null);
        assert_eq!(csv_field("a,b \"c\""), "\"a,b \"\"c\"\"\"");
    }

    #[test]
    fn r_22_png_crop() {
        let mut image = egui::ColorImage::new([4, 3], vec![egui::Color32::BLACK; 12]);
        image.pixels[4 + 1] = egui::Color32::from_rgb(10, 20, 30);
        let path = std::env::temp_dir().join(format!("nitpix-export-test-{}.png", std::process::id()));
        save_png(&image, egui::Rect::from_min_max(egui::pos2(1.0, 1.0), egui::pos2(3.0, 3.0)), &path).unwrap();
        let png = image::open(&path).unwrap().to_rgba8();
        assert_eq!(png.dimensions(), (2, 2));
        assert_eq!(png.get_pixel(0, 0).0, [10, 20, 30, 255]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn r_22_metrics_export_with_infinite_psnr() {
        use nitpix_metrics::{Component, Psnr, Ssim};

        use crate::job::{FrameMetrics, SlotMetrics};

        let c = |v: u16| Component {
            name: "Y",
            width: 8,
            height: 8,
            max: 255,
            samples: vec![v; 64],
            format: nitpix_core::PixelFormat::Gray8,
        };
        let (a, b) = ([c(10)], [c(12)]);
        let frame = |d: &[Component]| FrameMetrics {
            psnr: Psnr::compute(&a, d).unwrap(),
            ssim: Ssim::compute(&a, d).unwrap(),
            ms_ssim: None,
            flip: Some(0.25),
            delta_e: None,
        };
        let mut metrics = Metrics::new(None);
        metrics.results = vec![
            SlotMetrics::default(),
            SlotMetrics { frames: vec![Some(frame(&a)), None, Some(frame(&b))], ..Default::default() },
        ];
        let sources = ExportSources::of(&Session::default());
        let csv = metrics_csv(&metrics, &sources);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(
            lines[0],
            "frame,time_s,source,file,psnr_Y,mse_Y,psnr_avg,mse_avg,ssim_Y,ssim_all,ms_ssim,flip,delta_e,vmaf,cambi,xpsnr_y,xpsnr_u,xpsnr_v"
        );
        assert_eq!(lines.len(), 3, "frame 1 has no values: {csv}");
        assert!(lines[1].starts_with("0,,2,,inf,0,inf,0,1,1,,0.25,"), "{}", lines[1]);
        assert!(lines[2].starts_with("2,,2,,42.11"), "{}", lines[2]);

        let json = metrics_json(&metrics, &sources);
        let source = &json["sources"][0];
        assert_eq!(source["frames"][0]["psnr"]["Y"], json!("inf"));
        assert_eq!(source["frames"][1]["frame"], json!(2));
        assert_eq!(source["average"]["flip"], json!(0.25));
        // The average PSNR comes from the mean MSE (D-24): finite although one frame is ∞.
        assert!(source["average"]["psnr"].as_f64().unwrap().is_finite());
        // R-50: worst first; identical frames (∞ dB) are the best.
        assert_eq!(source["worst"]["psnr"][0]["frame"], json!(2));
        assert_eq!(source["worst"]["psnr"][1]["value"], json!("inf"));
        assert_eq!(source["worst"]["vmaf"], json!([]));
    }
}
