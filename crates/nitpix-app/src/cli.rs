//! `nitpix metrics`: the metrics job without a window (R-53, D-94). It opens the files, runs
//! `crate::job` in the foreground and writes the same CSV or JSON as the app's export.

#![expect(clippy::print_stdout, clippy::print_stderr, reason = "the command reports on the terminal")]

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use anyhow::{Context as _, Result, bail};
use nitpix_gpu::{AdapterPreference, GpuContext};
use nitpix_media::{AnySource, HwDecode, OpenOptions, VmafModel, VmafOptions};

use crate::export::{self, ExportSources};
use crate::job::{JobSettings, JobSource, Kernels, Roi, SlotMetrics, run};
use crate::metrics::{Kind, Metrics};
use crate::slot::{ColorOverride, Gpu};

pub(crate) const USAGE: &str = "usage: nitpix metrics REFERENCE DISTORTED [DISTORTED...] --out <file.csv|json>
              [--metrics psnr,ssim,ms-ssim,flip,delta-e,vmaf,cambi,xpsnr] [--vmaf-model default|neg|4k]
              [--roi x,y,w,h] [--offset n[,n...]] [--software-decode]
  PSNR and SSIM are always computed; without --metrics also MS-SSIM, FLIP and ΔE.
  --offset shifts each distorted file by n frames (one value per file, D-14).";

struct Args {
    files: Vec<PathBuf>,
    out: PathBuf,
    settings: JobSettings,
    offsets: Vec<i64>,
    software_decode: bool,
}

#[expect(clippy::exit, reason = "--help prints the usage and ends")]
fn parse(args: impl Iterator<Item = std::ffi::OsString>) -> Result<Args> {
    let mut args = args.peekable();
    let mut files = Vec::new();
    let mut out = None;
    let mut settings = JobSettings {
        reference: 0,
        slots: Vec::new(),
        roi: None,
        vmaf: false,
        vmaf_options: VmafOptions::default(),
        ms_ssim: true,
        flip: true,
        xpsnr: false,
        delta_e: true,
    };
    let mut offsets = Vec::new();
    let mut software_decode = false;
    let value = |args: &mut std::iter::Peekable<_>, flag: &str| -> Result<String> {
        let v: Option<std::ffi::OsString> = args.next();
        Ok(v.with_context(|| format!("{flag} needs a value\n{USAGE}"))?.to_string_lossy().into_owned())
    };
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--out") => out = Some(PathBuf::from(value(&mut args, "--out")?)),
            Some("--metrics") => {
                (settings.ms_ssim, settings.flip, settings.delta_e) = (false, false, false);
                for name in value(&mut args, "--metrics")?.split(',') {
                    match name.trim() {
                        "psnr" | "ssim" => {}
                        "ms-ssim" => settings.ms_ssim = true,
                        "flip" => settings.flip = true,
                        "delta-e" => settings.delta_e = true,
                        "vmaf" => settings.vmaf = true,
                        "cambi" => (settings.vmaf, settings.vmaf_options.cambi) = (true, true),
                        "xpsnr" => settings.xpsnr = true,
                        other => bail!("unknown metric `{other}`\n{USAGE}"),
                    }
                }
            }
            Some("--vmaf-model") => {
                settings.vmaf_options.model = match value(&mut args, "--vmaf-model")?.as_str() {
                    "default" => VmafModel::V061,
                    "neg" => VmafModel::V061Neg,
                    "4k" => VmafModel::FourK,
                    other => bail!("unknown VMAF model `{other}`\n{USAGE}"),
                };
            }
            Some("--roi") => {
                let v: Vec<u32> = value(&mut args, "--roi")?
                    .split(',')
                    .map(|n| n.trim().parse())
                    .collect::<Result<_, _>>()
                    .context("--roi needs x,y,w,h")?;
                let [x, y, w, h] = v[..] else { bail!("--roi needs x,y,w,h") };
                settings.roi = Some(Roi { x, y, w, h });
            }
            Some("--offset") => {
                offsets = value(&mut args, "--offset")?
                    .split(',')
                    .map(|n| n.trim().parse())
                    .collect::<Result<_, _>>()
                    .context("--offset needs whole frame numbers")?;
            }
            Some("--software-decode") => software_decode = true,
            Some("-h" | "--help") => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            Some(flag) if flag.starts_with("--") => bail!("unknown option `{flag}`\n{USAGE}"),
            _ => files.push(PathBuf::from(arg)),
        }
    }
    if files.len() < 2 {
        bail!("a reference and at least one distorted file are needed\n{USAGE}");
    }
    if offsets.len() > files.len() - 1 {
        bail!("{} offsets for {} distorted files", offsets.len(), files.len() - 1);
    }
    let out = out.with_context(|| format!("--out is required\n{USAGE}"))?;
    Ok(Args { files, out, settings, offsets, software_decode })
}

/// Runs `nitpix metrics …`; returns whether every source was compared.
pub(crate) fn metrics(args: impl Iterator<Item = std::ffi::OsString>) -> Result<bool> {
    let Args { files, out, mut settings, offsets, software_decode } = parse(args)?;
    // Tests in CI ask for the software adapter, as the GPU tests do.
    let software_only = std::env::var_os("NITPIX_REQUIRE_SOFTWARE_ADAPTER").is_some_and(|v| v == "1");
    let ctx = if software_only {
        GpuContext::new_headless(AdapterPreference::Software)
    } else {
        GpuContext::new_headless(AdapterPreference::HighPerformance)
            .or_else(|_| GpuContext::new_headless(AdapterPreference::Software))
    }
    .context("no GPU adapter for the metric kernels")?;
    tracing::info!(adapter = %ctx.adapter.get_info().name, "metrics on the GPU");
    let kernels = Kernels::new(&Gpu { device: ctx.device.clone(), queue: ctx.queue });

    let hw = if software_decode { HwDecode::Off } else { HwDecode::Auto };
    let options = OpenOptions { hw, ..Default::default() };
    let mut sources = Vec::new();
    let mut reference_size = None;
    for (slot, path) in files.iter().enumerate() {
        let source = AnySource::open(path, options).with_context(|| format!("opening {}", path.display()))?;
        let info = source.info();
        let duration = info.video.avg_frame_rate.map_or(1.0 / 25.0, |r| 1.0 / r.as_f64().max(1.0));
        let mut timing = source.index().timing(duration);
        if slot > 0 {
            timing.set_offset_frames(offsets.get(slot - 1).copied().unwrap_or(0));
        }
        reference_size.get_or_insert((info.video.width, info.video.height));
        sources.push(JobSource { slot, path: path.clone(), options, timing, color: ColorOverride::default() });
    }
    let (width, height) = reference_size.context("no files")?;
    if let Some(roi) = settings.roi {
        settings.roi = Some(roi.snapped(width, height).context("the region is outside the frame")?);
    }

    let total = sources[0].timing.len();
    let mut results = vec![SlotMetrics { frames: vec![None; total], ..Default::default() }; sources.len()];
    let mut done = 0;
    let (tx, rx) = crossbeam_channel::unbounded();
    let cancel = AtomicBool::new(false);
    let started = std::time::Instant::now();
    let (job_sources, job_settings, job_kernels, job_cancel) = (&sources, &settings, &kernels, &cancel);
    std::thread::scope(|scope| -> Result<()> {
        // The sender moves into the job and closes when it returns, which ends the loop below.
        let job = scope.spawn(move || run(job_sources, job_settings, job_kernels, job_cancel, &|e| drop(tx.send(e))));
        let mut last = 0;
        for event in &rx {
            event.apply(&mut results, &mut done);
            if done >= last + 50 || done == total {
                eprint!("\r{done} / {total} frames");
                last = done;
            }
        }
        eprintln!();
        job.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)).map_err(|e| anyhow::anyhow!(e))
    })?;
    tracing::info!(frames = done, seconds = format!("{:.2}", started.elapsed().as_secs_f64()), "metrics done");

    let mut metrics = Metrics::new(None);
    (metrics.results, metrics.done, metrics.total, metrics.roi) = (results, done, total, settings.roi);
    let times = (0..total).map(|n| sources[0].timing.time_of(n)).collect();
    let export = ExportSources { reference: 0, files: files.clone(), times };
    export::save_metrics(&metrics, &export, &out)?;

    let mut complete = true;
    for (slot, m) in metrics.results.iter().enumerate().skip(1) {
        let name = files[slot].display();
        if let Some(e) = &m.error {
            println!("{name}: {e}");
            complete = false;
            continue;
        }
        let values: Vec<String> = Kind::ALL
            .iter()
            .filter_map(|k| k.summary(m).map(|(mean, _, _)| format!("{} {}", k.short(), k.format(mean))))
            .collect();
        println!("{name}: {}", values.join(", "));
        for (what, failed) in [
            ("VMAF", m.vmaf.as_ref().and_then(|v| v.as_ref().err())),
            ("XPSNR", m.xpsnr.as_ref().and_then(|v| v.as_ref().err())),
        ] {
            if let Some(e) = failed {
                println!("{name}: {what}: {e}");
                complete = false;
            }
        }
    }
    println!("written to {}", out.display());
    Ok(complete)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> impl Iterator<Item = std::ffi::OsString> {
        list.iter().map(|s| std::ffi::OsString::from(*s)).collect::<Vec<_>>().into_iter()
    }

    #[test]
    fn r_53_arguments() {
        let a = parse(args(&["r.mp4", "d.mp4", "--out", "m.csv", "--metrics", "psnr,vmaf,cambi", "--offset", "2"]))
            .unwrap();
        assert_eq!(a.files.len(), 2);
        assert!(a.settings.vmaf && a.settings.vmaf_options.cambi && !a.settings.flip && !a.settings.ms_ssim);
        assert_eq!(a.offsets, [2]);
        let a =
            parse(args(&["r.mp4", "d.mp4", "--out", "m.json", "--roi", "2,4,30,20", "--vmaf-model", "neg"])).unwrap();
        assert_eq!(a.settings.roi, Some(Roi { x: 2, y: 4, w: 30, h: 20 }));
        assert_eq!(a.settings.vmaf_options.model, VmafModel::V061Neg);
        assert!(a.settings.flip && a.settings.delta_e, "defaults without --metrics");
        assert!(parse(args(&["r.mp4", "--out", "m.csv"])).is_err(), "one file");
        assert!(parse(args(&["r.mp4", "d.mp4"])).is_err(), "no --out");
        assert!(parse(args(&["r.mp4", "d.mp4", "--out", "m.csv", "--metrics", "bogus"])).is_err());
        assert!(parse(args(&["r.mp4", "d.mp4", "--out", "m.csv", "--offset", "1,2"])).is_err(), "too many offsets");
    }
}
