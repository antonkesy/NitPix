//! Metric maps for the difference view (R-44): the SSIM or FLIP map of the frame pair the views
//! show, computed on a thread of its own. It decodes the two frames again on the copy path, as the
//! metrics job does, so a map's mean is the frame's SSIM or FLIP value. Requests made while one
//! is computed replace each other: during playback the map follows as fast as it can.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;
use nitpix_gpu::display::DisplayConverter;
use nitpix_gpu::maps::MetricMap;
use nitpix_gpu::view::DiffMode;
use nitpix_media::{OpenOptions, Source};
use nitpix_metrics::components;
use nitpix_metrics::flip::{self, Exposures};

use crate::metrics::Kernels;
use crate::session::{Layout, Session};
use crate::slot::ColorOverride;

/// One side of the pair: which slot, which of its frames, and how its color is read.
#[derive(Clone, Debug)]
struct Side {
    /// A slot's id is new whenever a file is opened into it, with new options.
    id: u64,
    path: PathBuf,
    options: OpenOptions,
    color: ColorOverride,
    frame: usize,
}

impl PartialEq for Side {
    fn eq(&self, other: &Self) -> bool {
        (self.id, &self.path, self.color, self.frame) == (other.id, &other.path, other.color, other.frame)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Key {
    mode: DiffMode,
    a: Side,
    b: Side,
}

impl Key {
    /// The same map for other frames: kept on screen while the new one is computed.
    fn same_pair(&self, other: &Key) -> bool {
        self.mode == other.mode && self.a.id == other.a.id && self.b.id == other.b.id
    }
}

type Outcome = (Key, Result<MetricMap, String>);

pub struct MapWorker {
    requests: Option<Sender<Key>>,
    results: Receiver<Outcome>,
    /// The map last asked for.
    wanted: Option<Key>,
    /// The newest map that arrived, and the request it answers.
    current: Option<(Key, Result<Arc<MetricMap>, String>)>,
}

/// What the difference view draws.
pub struct ShownMap {
    pub map: Option<Arc<MetricMap>>,
    /// "Computing…" or why there is no map.
    pub note: Option<String>,
}

impl MapWorker {
    pub fn new(kernels: Option<Arc<Kernels>>, ctx: &egui::Context) -> Self {
        let (results_tx, results) = unbounded();
        let requests = kernels.map(|kernels| {
            let (tx, rx) = unbounded();
            let ctx = ctx.clone();
            std::thread::Builder::new()
                .name("metric map".into())
                .spawn(move || work(&rx, &results_tx, &kernels, &ctx))
                .expect("spawning the metric map thread");
            tx
        });
        Self { requests, results, wanted: None, current: None }
    }

    /// Asks for the map the views need now, takes in finished ones and says what to draw.
    pub fn update(&mut self, session: &Session) -> Option<ShownMap> {
        while let Ok((key, result)) = self.results.try_recv() {
            self.current = Some((key, result.map(Arc::new)));
        }
        let wanted = wanted(session);
        if wanted != self.wanted {
            if let (Some(key), Some(tx)) = (&wanted, &self.requests) {
                let _ = tx.send(key.clone());
            }
            self.wanted = wanted;
        }
        let wanted = self.wanted.as_ref()?;
        if self.requests.is_none() {
            return Some(ShownMap { map: None, note: Some("Metric maps need a GPU".to_owned()) });
        }
        Some(match &self.current {
            Some((key, result)) if key == wanted => match result {
                Ok(map) => ShownMap { map: Some(map.clone()), note: None },
                Err(e) => ShownMap { map: None, note: Some(e.clone()) },
            },
            Some((key, Ok(map))) if key.same_pair(wanted) => {
                ShownMap { map: Some(map.clone()), note: Some(format!("Map of frame {}, computing…", key.a.frame)) }
            }
            _ => ShownMap { map: None, note: Some("Computing the map…".to_owned()) },
        })
    }
}

/// The map of the shown frames, when the difference view shows a map mode.
fn wanted(session: &Session) -> Option<Key> {
    if session.layout != Layout::Difference || !session.diff.mode.is_map() {
        return None;
    }
    let side = |i: usize| {
        let slot = session.slots.get(i)?;
        Some(Side {
            id: slot.id,
            path: slot.path.clone(),
            options: OpenOptions { zero_copy: false, ..slot.options.clone() },
            color: slot.color_override(),
            frame: slot.shown.as_ref()?.frame.meta.number,
        })
    };
    let (a, b) = session.diff_pair()?;
    Some(Key { mode: session.diff.mode, a: side(a)?, b: side(b)? })
}

fn work(requests: &Receiver<Key>, results: &Sender<Outcome>, kernels: &Kernels, ctx: &egui::Context) {
    let converter = DisplayConverter::new(&kernels.gpu.device, &kernels.gpu.queue);
    // Open decoders by slot, so stepping through frames doesn't reopen the files.
    let mut sources: HashMap<u64, (PathBuf, Source)> = HashMap::new();
    while let Ok(mut key) = requests.recv() {
        while let Ok(newer) = requests.try_recv() {
            key = newer;
        }
        let mut frame = |side: &Side| -> Result<nitpix_core::Frame, String> {
            if sources.get(&side.id).is_none_or(|(p, _)| *p != side.path) {
                let source = Source::open(&side.path, side.options.clone()).map_err(|e| e.to_string())?;
                sources.insert(side.id, (side.path.clone(), source));
            }
            let (_, source) = sources.get_mut(&side.id).expect("inserted above");
            source.frame(side.frame).map(|f| f.frame).map_err(|e| e.to_string())
        };
        let result = (|| -> Result<MetricMap, String> {
            let (a, b) = (frame(&key.a)?, frame(&key.b)?);
            if (a.width, a.height) != (b.width, b.height) {
                return Err("The map needs equal sizes".to_owned());
            }
            match key.mode {
                DiffMode::SsimMap => {
                    let ca = components(&a).map_err(|e| e.to_string())?;
                    let cb = components(&b).map_err(|e| e.to_string())?;
                    let (ga, gb) = (kernels.metrics.upload(&ca), kernels.metrics.upload(&cb));
                    kernels.metrics.ssim_map(&ga, &gb).map_err(|e| e.to_string())
                }
                _ => {
                    // As the metrics job: the display path's linear light, in BT.709 (D-78).
                    let linear = |f: &nitpix_core::Frame, color: &ColorOverride| {
                        let display = converter
                            .convert(f, &color.apply(f.color))
                            .ok_or_else(|| "This format can't be shown".to_owned())?;
                        let rgb = kernels.flip.from_working(&display.working_view, f.width, f.height);
                        Ok::<_, String>((rgb, display.conversion.is_hdr()))
                    };
                    let ((ra, hdr), (rb, _)) = (linear(&a, &key.a.color)?, linear(&b, &key.b.color)?);
                    let exposures = hdr.then(|| Exposures::of(&kernels.flip.download(&ra)));
                    Ok(kernels.flip.map(&ra, &rb, flip::default_ppd(), exposures))
                }
            }
        })();
        if results.send((key, result)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}
