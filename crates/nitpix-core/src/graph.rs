//! A slot's pipeline: a linear chain of nodes from the source to the view.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use crate::error::{Error, Result};
use crate::frame::{Frame, FrameInfo};
use crate::node::{Node, NodeCtx, NodeKind, ParamValue};
use crate::time::Timestamp;

/// Identifies a loaded source. The same source can feed several slots (R-27).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourceId(pub u64);

/// Key of a cached node output: the source, the frame and a hash of the parameters of this
/// node and every node before it. A parameter change therefore invalidates only the nodes
/// from that point on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CacheKey {
    pub source: SourceId,
    pub pts: Timestamp,
    pub chain_hash: u64,
}

struct Entry {
    node: Box<dyn Node>,
    /// Current parameter values, in the order of `node.params()`. The pipeline is the source of
    /// truth for them, so they can be hashed and saved in sessions without asking the node.
    values: Vec<(String, ParamValue)>,
    /// Hash of this entry and every entry before it.
    chain_hash: u64,
}

pub struct Pipeline {
    source: SourceId,
    entries: Vec<Entry>,
}

impl Pipeline {
    pub fn new(source: SourceId) -> Self {
        Self { source, entries: Vec::new() }
    }

    pub fn source(&self) -> SourceId {
        self.source
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn node(&self, index: usize) -> Option<&dyn Node> {
        self.entries.get(index).map(|e| e.node.as_ref())
    }

    pub fn param_values(&self, index: usize) -> Option<&[(String, ParamValue)]> {
        self.entries.get(index).map(|e| e.values.as_slice())
    }

    /// Appends a node. Its parameters start at their defaults.
    pub fn push(&mut self, node: Box<dyn Node>) {
        let index = self.entries.len();
        self.entries.push(Self::entry(node));
        self.rehash_from(index);
    }

    pub fn insert(&mut self, index: usize, node: Box<dyn Node>) -> Result<()> {
        if index > self.entries.len() {
            return Err(Error::NodeIndex { index, len: self.entries.len() });
        }
        self.entries.insert(index, Self::entry(node));
        self.rehash_from(index);
        Ok(())
    }

    pub fn remove(&mut self, index: usize) -> Result<Box<dyn Node>> {
        self.check_index(index)?;
        let entry = self.entries.remove(index);
        self.rehash_from(index);
        Ok(entry.node)
    }

    /// Moves the node at `from` so it ends up at index `to`.
    pub fn move_node(&mut self, from: usize, to: usize) -> Result<()> {
        self.check_index(from)?;
        self.check_index(to)?;
        let entry = self.entries.remove(from);
        self.entries.insert(to, entry);
        self.rehash_from(from.min(to));
        Ok(())
    }

    /// Validates `value` against the node's [`crate::ParamSpec`], applies it to the node and
    /// records it. On error nothing changes.
    pub fn set_param(&mut self, index: usize, key: &str, value: ParamValue) -> Result<()> {
        self.check_index(index)?;
        let entry = &mut self.entries[index];
        let spec =
            entry.node.params().iter().find(|s| s.key == key).ok_or_else(|| Error::UnknownParam(key.to_owned()))?;
        spec.validate(&value)?;
        entry.node.set_param(key, value.clone())?;
        if let Some(slot) = entry.values.iter_mut().find(|(k, _)| k == key) {
            slot.1 = value;
        }
        if entry.node.kind() == NodeKind::Sequential {
            entry.node.reset();
        }
        self.rehash_from(index);
        Ok(())
    }

    /// Cache key of the output of node `index` for the frame at `pts`.
    pub fn cache_key(&self, index: usize, pts: Timestamp) -> Result<CacheKey> {
        self.check_index(index)?;
        Ok(CacheKey { source: self.source, pts, chain_hash: self.entries[index].chain_hash })
    }

    /// Frame info after every node, in order (R-39).
    pub fn node_infos(&self, input: &FrameInfo) -> Result<Vec<FrameInfo>> {
        let mut info = *input;
        self.entries
            .iter()
            .map(|e| {
                info = e.node.output_info(&info)?;
                Ok(info)
            })
            .collect()
    }

    /// Frame info at the end of the pipeline.
    pub fn output_info(&self, input: &FrameInfo) -> Result<FrameInfo> {
        Ok(self.node_infos(input)?.last().copied().unwrap_or(*input))
    }

    /// Runs `frame` through every node synchronously. Only for pipelines of stateless nodes;
    /// sequential nodes are driven by the scheduler (M6/M8).
    pub fn process(&mut self, ctx: &mut NodeCtx, frame: &Frame) -> Result<Frame> {
        if let Some(e) = self.entries.iter().find(|e| e.node.kind() == NodeKind::Sequential) {
            return Err(Error::Unsupported(format!(
                "node `{}` is sequential and needs the pipeline scheduler",
                e.node.id()
            )));
        }
        let mut current = frame.clone();
        for entry in &mut self.entries {
            current = entry.node.process(ctx, &current)?;
        }
        Ok(current)
    }

    fn entry(node: Box<dyn Node>) -> Entry {
        let values = node.params().iter().map(|s| (s.key.clone(), s.default.clone())).collect();
        Entry { node, values, chain_hash: 0 }
    }

    fn check_index(&self, index: usize) -> Result<()> {
        if index < self.entries.len() { Ok(()) } else { Err(Error::NodeIndex { index, len: self.entries.len() }) }
    }

    fn rehash_from(&mut self, start: usize) {
        let mut prev = if start == 0 { 0 } else { self.entries[start - 1].chain_hash };
        for entry in &mut self.entries[start..] {
            // DefaultHasher is deterministic within a build, which is all the in-memory cache needs.
            let mut h = DefaultHasher::new();
            prev.hash(&mut h);
            entry.node.id().hash(&mut h);
            entry.values.hash(&mut h);
            prev = h.finish();
            entry.chain_hash = prev;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::ColorInfo;
    use crate::format::PixelFormat;
    use crate::frame::{FrameStorage, Plane};
    use crate::node::{ParamKind, ParamSpec};
    use crate::time::Rational;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Adds a constant to every Gray8 sample.
    struct Offset {
        specs: Vec<ParamSpec>,
        amount: i64,
    }

    impl Offset {
        fn new() -> Self {
            let specs = vec![ParamSpec {
                key: "amount".into(),
                label: "Amount".into(),
                kind: ParamKind::Int { min: -255, max: 255 },
                default: ParamValue::Int(0),
            }];
            Self { specs, amount: 0 }
        }
    }

    impl Node for Offset {
        fn id(&self) -> &str {
            "test.offset"
        }
        fn params(&self) -> &[ParamSpec] {
            &self.specs
        }
        fn set_param(&mut self, key: &str, value: ParamValue) -> Result<()> {
            match (key, value) {
                ("amount", ParamValue::Int(13)) => {
                    Err(Error::InvalidParam { key: key.into(), reason: "unlucky".into() })
                }
                ("amount", ParamValue::Int(v)) => {
                    self.amount = v;
                    Ok(())
                }
                (k, _) => Err(Error::UnknownParam(k.into())),
            }
        }
        fn output_info(&self, input: &FrameInfo) -> Result<FrameInfo> {
            Ok(*input)
        }
        fn process(&mut self, _ctx: &mut NodeCtx, input: &Frame) -> Result<Frame> {
            let plane = &input.cpu_planes().expect("CPU frame")[0];
            let data: Vec<u8> =
                plane.data().iter().map(|&s| (i64::from(s) + self.amount).clamp(0, 255) as u8).collect();
            Frame::new(input.pts, input.info(), FrameStorage::Cpu(vec![Plane::new(data, plane.stride())]))
        }
    }

    /// Halves the width; checks that infos chain.
    struct HalfWidth;

    impl Node for HalfWidth {
        fn id(&self) -> &str {
            "test.half_width"
        }
        fn params(&self) -> &[ParamSpec] {
            &[]
        }
        fn set_param(&mut self, key: &str, _: ParamValue) -> Result<()> {
            Err(Error::UnknownParam(key.into()))
        }
        fn output_info(&self, input: &FrameInfo) -> Result<FrameInfo> {
            Ok(FrameInfo { width: input.width / 2, ..*input })
        }
        fn process(&mut self, _ctx: &mut NodeCtx, _input: &Frame) -> Result<Frame> {
            Err(Error::Unsupported("test only".into()))
        }
    }

    struct Encoder {
        resets: Arc<AtomicUsize>,
        specs: Vec<ParamSpec>,
    }

    impl Node for Encoder {
        fn id(&self) -> &str {
            "test.encoder"
        }
        fn kind(&self) -> NodeKind {
            NodeKind::Sequential
        }
        fn params(&self) -> &[ParamSpec] {
            &self.specs
        }
        fn set_param(&mut self, _: &str, _: ParamValue) -> Result<()> {
            Ok(())
        }
        fn output_info(&self, input: &FrameInfo) -> Result<FrameInfo> {
            Ok(*input)
        }
        fn process(&mut self, _: &mut NodeCtx, _: &Frame) -> Result<Frame> {
            Err(Error::Unsupported("sequential".into()))
        }
        fn reset(&mut self) {
            self.resets.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn gray_frame(values: &[u8]) -> Frame {
        let info = FrameInfo {
            width: values.len() as u32,
            height: 1,
            format: PixelFormat::Gray8,
            color: ColorInfo::default(),
        };
        let pts = Timestamp::new(0, Rational::new(1, 25).unwrap());
        Frame::new(pts, info, FrameStorage::Cpu(vec![Plane::new(values.to_vec(), values.len())])).unwrap()
    }

    fn pts(v: i64) -> Timestamp {
        Timestamp::new(v, Rational::new(1, 25).unwrap())
    }

    fn keys(p: &Pipeline) -> Vec<u64> {
        (0..p.len()).map(|i| p.cache_key(i, pts(0)).unwrap().chain_hash).collect()
    }

    #[test]
    fn param_change_invalidates_only_downstream_nodes() {
        let mut p = Pipeline::new(SourceId(1));
        for _ in 0..3 {
            p.push(Box::new(Offset::new()));
        }
        let before = keys(&p);
        p.set_param(1, "amount", ParamValue::Int(5)).unwrap();
        let after = keys(&p);
        assert_eq!(before[0], after[0]);
        assert_ne!(before[1], after[1]);
        assert_ne!(before[2], after[2]);

        // Setting the value back restores the original keys, so cached frames are reused.
        p.set_param(1, "amount", ParamValue::Int(0)).unwrap();
        assert_eq!(keys(&p), before);
    }

    #[test]
    fn cache_key_separates_sources_and_frames() {
        let mut a = Pipeline::new(SourceId(1));
        let mut b = Pipeline::new(SourceId(2));
        a.push(Box::new(Offset::new()));
        b.push(Box::new(Offset::new()));
        let ka = a.cache_key(0, pts(3)).unwrap();
        assert_ne!(ka, b.cache_key(0, pts(3)).unwrap());
        assert_ne!(ka, a.cache_key(0, pts(4)).unwrap());
        assert_eq!(ka.chain_hash, b.cache_key(0, pts(3)).unwrap().chain_hash);
        assert!(matches!(a.cache_key(1, pts(0)), Err(Error::NodeIndex { index: 1, len: 1 })));
    }

    #[test]
    fn rejected_params_change_nothing() {
        let mut p = Pipeline::new(SourceId(1));
        p.push(Box::new(Offset::new()));
        let before = keys(&p);
        // Out of the spec's range: rejected by the pipeline.
        assert!(p.set_param(0, "amount", ParamValue::Int(1000)).is_err());
        // In range but rejected by the node itself.
        assert!(p.set_param(0, "amount", ParamValue::Int(13)).is_err());
        assert!(matches!(p.set_param(0, "nope", ParamValue::Int(1)), Err(Error::UnknownParam(_))));
        assert_eq!(keys(&p), before);
        assert_eq!(p.param_values(0).unwrap(), &[("amount".to_string(), ParamValue::Int(0))]);
    }

    #[test]
    fn process_runs_nodes_in_order() {
        let mut p = Pipeline::new(SourceId(1));
        p.push(Box::new(Offset::new()));
        p.push(Box::new(Offset::new()));
        p.set_param(0, "amount", ParamValue::Int(100)).unwrap();
        p.set_param(1, "amount", ParamValue::Int(-50)).unwrap();
        let out = p.process(&mut NodeCtx::new(), &gray_frame(&[0, 200, 255])).unwrap();
        // 200 + 100 clamps to 255 before -50 is applied, so order matters.
        assert_eq!(out.cpu_planes().unwrap()[0].data(), &[50, 205, 205]);
    }

    #[test]
    fn empty_pipeline_is_identity() {
        let mut p = Pipeline::new(SourceId(1));
        let frame = gray_frame(&[1, 2, 3]);
        let out = p.process(&mut NodeCtx::new(), &frame).unwrap();
        assert_eq!(out.cpu_planes().unwrap()[0].data(), &[1, 2, 3]);
        assert_eq!(p.output_info(&frame.info()).unwrap(), frame.info());
    }

    #[test]
    fn infos_chain_through_nodes() {
        let mut p = Pipeline::new(SourceId(1));
        p.push(Box::new(HalfWidth));
        p.push(Box::new(HalfWidth));
        let input = gray_frame(&[0; 16]).info();
        let infos = p.node_infos(&input).unwrap();
        assert_eq!(infos.iter().map(|i| i.width).collect::<Vec<_>>(), [8, 4]);
        assert_eq!(p.output_info(&input).unwrap().width, 4);
    }

    #[test]
    fn insert_remove_and_reorder() {
        let mut p = Pipeline::new(SourceId(1));
        p.push(Box::new(Offset::new()));
        p.push(Box::new(HalfWidth));
        p.insert(0, Box::new(HalfWidth)).unwrap();
        let ids = |p: &Pipeline| (0..p.len()).map(|i| p.node(i).unwrap().id().to_owned()).collect::<Vec<_>>();
        assert_eq!(ids(&p), ["test.half_width", "test.offset", "test.half_width"]);

        let before = keys(&p);
        p.move_node(1, 0).unwrap();
        assert_eq!(ids(&p), ["test.offset", "test.half_width", "test.half_width"]);
        assert_ne!(keys(&p)[0], before[0]);

        assert_eq!(p.remove(0).unwrap().id(), "test.offset");
        assert_eq!(ids(&p), ["test.half_width", "test.half_width"]);
        assert!(p.remove(5).is_err());
        assert!(p.insert(3, Box::new(HalfWidth)).is_err());
        assert!(p.move_node(0, 2).is_err());
    }

    #[test]
    fn sequential_nodes_are_reset_on_param_change_and_refuse_sync_processing() {
        let specs = vec![ParamSpec {
            key: "crf".into(),
            label: "CRF".into(),
            kind: ParamKind::Int { min: 0, max: 51 },
            default: ParamValue::Int(23),
        }];
        let resets = Arc::new(AtomicUsize::new(0));
        let mut p = Pipeline::new(SourceId(1));
        p.push(Box::new(Encoder { resets: resets.clone(), specs }));
        p.set_param(0, "crf", ParamValue::Int(28)).unwrap();
        assert_eq!(resets.load(Ordering::Relaxed), 1);
        assert!(matches!(p.process(&mut NodeCtx::new(), &gray_frame(&[0])), Err(Error::Unsupported(_))));

        // Default send/receive on a stateless node report that it isn't sequential.
        let mut offset = Offset::new();
        assert!(matches!(offset.send(&mut NodeCtx::new(), None), Err(Error::Unsupported(_))));
        assert!(matches!(offset.receive(&mut NodeCtx::new()), Err(Error::Unsupported(_))));
    }
}
