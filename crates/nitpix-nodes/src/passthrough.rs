use nitpix_core::{Error, Frame, FrameInfo, Node, NodeCtx, ParamSpec, ParamValue, Result};

/// Passes frames through untouched: same format, same color, same storage (D-03).
#[derive(Debug, Default)]
pub struct Passthrough;

impl Passthrough {
    pub const ID: &'static str = "passthrough";
}

impl Node for Passthrough {
    fn id(&self) -> &str {
        Self::ID
    }

    fn params(&self) -> &[ParamSpec] {
        &[]
    }

    fn set_param(&mut self, key: &str, _value: ParamValue) -> Result<()> {
        Err(Error::UnknownParam(key.to_owned()))
    }

    fn output_info(&self, input: &FrameInfo) -> Result<FrameInfo> {
        Ok(*input)
    }

    fn process(&mut self, _ctx: &mut NodeCtx, input: &Frame) -> Result<Frame> {
        Ok(input.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nitpix_core::{
        ColorInfo, ColorRange, FrameStorage, GpuHandle, Matrix, NodeKind, Pipeline, PixelFormat, Plane, Primaries,
        Rational, SourceId, Timestamp, Transfer,
    };

    fn pq_info() -> FrameInfo {
        FrameInfo {
            width: 4,
            height: 2,
            format: PixelFormat::Yuv420P10,
            color: ColorInfo {
                primaries: Primaries::Bt2020,
                transfer: Transfer::Pq,
                matrix: Matrix::Bt2020Ncl,
                range: ColorRange::Limited,
                ..Default::default()
            },
        }
    }

    fn pts() -> Timestamp {
        Timestamp::new(1001, Rational::new(1, 24_000).unwrap())
    }

    #[test]
    fn passes_cpu_frames_through_bit_exact() {
        let info = pq_info();
        let luma: Vec<u8> = (0..16u8).collect(); // 4×2 samples × 2 bytes
        let planes = vec![Plane::new(luma, 8), Plane::new(vec![1, 2, 3, 4], 4), Plane::new(vec![5, 6, 7, 8], 4)];
        let frame = Frame::new(pts(), info, FrameStorage::Cpu(planes)).unwrap();

        let mut node = Passthrough;
        let out = node.process(&mut NodeCtx::new(), &frame).unwrap();
        assert_eq!(out.info(), info, "format and color tags are unchanged");
        assert_eq!(out.pts, frame.pts);
        assert_eq!(out.cpu_planes(), frame.cpu_planes());
        assert_eq!(node.output_info(&info).unwrap(), info);
    }

    #[test]
    fn passes_gpu_storage_through_without_copying() {
        let frame = Frame::new(pts(), pq_info(), FrameStorage::Gpu(GpuHandle::new(42u64))).unwrap();
        let out = Passthrough.process(&mut NodeCtx::new(), &frame).unwrap();
        let (FrameStorage::Gpu(a), FrameStorage::Gpu(b)) = (&frame.storage, &out.storage) else {
            panic!("expected GPU storage");
        };
        assert!(std::ptr::eq(a.downcast_ref::<u64>().unwrap(), b.downcast_ref::<u64>().unwrap()));
    }

    #[test]
    fn has_no_params_and_is_stateless() {
        let mut node = Passthrough;
        assert!(node.params().is_empty());
        assert_eq!(node.kind(), NodeKind::Stateless);
        assert!(!node.is_expensive());
        assert!(matches!(node.set_param("x", ParamValue::Bool(true)), Err(Error::UnknownParam(_))));
    }

    #[test]
    fn works_in_a_pipeline() {
        let mut pipeline = Pipeline::new(SourceId(0));
        pipeline.push(Box::new(Passthrough));
        pipeline.push(Box::new(Passthrough));
        let frame = Frame::new(pts(), pq_info(), FrameStorage::Gpu(GpuHandle::new(()))).unwrap();
        let out = pipeline.process(&mut NodeCtx::new(), &frame).unwrap();
        assert_eq!(out.info(), frame.info());
        assert_eq!(pipeline.output_info(&frame.info()).unwrap(), frame.info());
    }
}
