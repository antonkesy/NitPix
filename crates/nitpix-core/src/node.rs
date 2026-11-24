//! The [`Node`] trait and its parameter description.

use std::any::Any;
use std::hash::{Hash, Hasher};

use crate::error::{Error, Result};
use crate::format::PixelFormat;
use crate::frame::{Frame, FrameInfo};

/// How a node turns input frames into output frames (D-06).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    /// The output depends only on the current input frame. Uses [`Node::process`].
    Stateless,
    /// Keeps state across frames and may delay output (encoders, temporal filters and models).
    /// Uses [`Node::send`], [`Node::receive`] and [`Node::reset`].
    Sequential,
}

/// What a node needs as input. The pipeline inserts an explicit convert node when the
/// incoming frame doesn't match (D-03).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatRequirement {
    Any,
    /// Linear-light `Rgba16F` in BT.2020 primaries, see [`crate::ColorInfo::WORKING_RGB`].
    WorkingRgb,
    Format(PixelFormat),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ParamKind {
    Bool,
    Int {
        min: i64,
        max: i64,
    },
    Float {
        min: f64,
        max: f64,
    },
    /// One of `options`, stored as [`ParamValue::Text`].
    Choice {
        options: Vec<String>,
    },
    Text,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ParamValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

impl Hash for ParamValue {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::Bool(v) => v.hash(state),
            Self::Int(v) => v.hash(state),
            // Hash the bits so 0.5 and 0.5 agree; NaN is rejected by ParamSpec::validate.
            Self::Float(v) => v.to_bits().hash(state),
            Self::Text(v) => v.hash(state),
        }
    }
}

/// One parameter of a node. Drives the side-panel UI and is checked before a value reaches
/// [`Node::set_param`].
#[derive(Clone, Debug, PartialEq)]
pub struct ParamSpec {
    pub key: String,
    pub label: String,
    pub kind: ParamKind,
    pub default: ParamValue,
}

impl ParamSpec {
    /// Checks that `value` has the right type and lies in range.
    pub fn validate(&self, value: &ParamValue) -> Result<()> {
        let invalid = |reason: String| Err(Error::InvalidParam { key: self.key.clone(), reason });
        match (&self.kind, value) {
            (ParamKind::Bool, ParamValue::Bool(_)) | (ParamKind::Text, ParamValue::Text(_)) => Ok(()),
            (ParamKind::Int { min, max }, ParamValue::Int(v)) => {
                if (min..=max).contains(&v) {
                    Ok(())
                } else {
                    invalid(format!("{v} is outside {min}..={max}"))
                }
            }
            (ParamKind::Float { min, max }, ParamValue::Float(v)) => {
                if (min..=max).contains(&v) {
                    Ok(())
                } else {
                    invalid(format!("{v} is outside {min}..={max}"))
                }
            }
            (ParamKind::Choice { options }, ParamValue::Text(v)) => {
                if options.contains(v) {
                    Ok(())
                } else {
                    invalid(format!("`{v}` is not one of {options:?}"))
                }
            }
            (kind, value) => invalid(format!("expected {kind:?}, got {value:?}")),
        }
    }
}

/// Per-call context for a node. Holds services such as the GPU context, which live in other
/// crates and are passed in opaquely, so this crate stays free of GPU types (D-05).
#[derive(Default)]
pub struct NodeCtx<'a> {
    services: Option<&'a (dyn Any + Send + Sync)>,
}

impl<'a> NodeCtx<'a> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_services(services: &'a (dyn Any + Send + Sync)) -> Self {
        Self { services: Some(services) }
    }

    /// The services object, if it has type `T`.
    pub fn services<T: Any>(&self) -> Option<&'a T> {
        self.services?.downcast_ref::<T>()
    }
}

/// A processing step in a slot's pipeline.
pub trait Node: Send {
    /// Stable identifier of the node type, e.g. `"passthrough"`.
    fn id(&self) -> &str;

    fn kind(&self) -> NodeKind {
        NodeKind::Stateless
    }

    /// The node's parameters; drives the side-panel UI.
    fn params(&self) -> &[ParamSpec];

    /// Applies a parameter. The pipeline has already checked the value against the
    /// [`ParamSpec`]; nodes may reject it for their own reasons (e.g. an invalid filtergraph).
    fn set_param(&mut self, key: &str, value: ParamValue) -> Result<()>;

    fn input_requirement(&self) -> FormatRequirement {
        FormatRequirement::Any
    }

    /// What this node produces for frames described by `input`.
    fn output_info(&self, input: &FrameInfo) -> Result<FrameInfo>;

    /// Expensive nodes (encode, ONNX) run ahead of the playhead and are cached.
    fn is_expensive(&self) -> bool {
        false
    }

    /// Stateless nodes: process one frame.
    fn process(&mut self, ctx: &mut NodeCtx, input: &Frame) -> Result<Frame>;

    /// Sequential nodes: feed the next input frame, or `None` to flush.
    fn send(&mut self, _ctx: &mut NodeCtx, _input: Option<&Frame>) -> Result<()> {
        Err(Error::Unsupported(format!("node `{}` is not sequential", self.id())))
    }

    /// Sequential nodes: take the next finished frame, if one is ready.
    fn receive(&mut self, _ctx: &mut NodeCtx) -> Result<Option<Frame>> {
        Err(Error::Unsupported(format!("node `{}` is not sequential", self.id())))
    }

    /// Sequential nodes: drop all state, e.g. after a parameter change.
    fn reset(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::hash_map::DefaultHasher;

    fn spec(kind: ParamKind, default: ParamValue) -> ParamSpec {
        ParamSpec { key: "k".into(), label: "K".into(), kind, default }
    }

    #[test]
    fn validate_ranges_and_types() {
        let int = spec(ParamKind::Int { min: 1, max: 8 }, ParamValue::Int(2));
        assert!(int.validate(&ParamValue::Int(8)).is_ok());
        assert!(int.validate(&ParamValue::Int(9)).is_err());
        assert!(int.validate(&ParamValue::Float(2.0)).is_err());

        let float = spec(ParamKind::Float { min: 0.0, max: 1.0 }, ParamValue::Float(0.5));
        assert!(float.validate(&ParamValue::Float(1.0)).is_ok());
        assert!(float.validate(&ParamValue::Float(f64::NAN)).is_err());
        assert!(float.validate(&ParamValue::Float(-0.1)).is_err());

        let choice = spec(
            ParamKind::Choice { options: vec!["lanczos".into(), "spline".into()] },
            ParamValue::Text("lanczos".into()),
        );
        assert!(choice.validate(&ParamValue::Text("spline".into())).is_ok());
        assert!(matches!(
            choice.validate(&ParamValue::Text("bogus".into())),
            Err(Error::InvalidParam { key, .. }) if key == "k"
        ));
    }

    #[test]
    fn param_value_hash_distinguishes_types() {
        let h = |v: &ParamValue| {
            let mut s = DefaultHasher::new();
            v.hash(&mut s);
            s.finish()
        };
        assert_eq!(h(&ParamValue::Float(0.5)), h(&ParamValue::Float(0.5)));
        assert_ne!(h(&ParamValue::Int(1)), h(&ParamValue::Bool(true)));
        assert_ne!(h(&ParamValue::Float(1.0)), h(&ParamValue::Float(2.0)));
    }

    #[test]
    fn node_ctx_services_downcast() {
        struct Gpu(u8);
        let gpu = Gpu(3);
        let ctx = NodeCtx::with_services(&gpu);
        assert_eq!(ctx.services::<Gpu>().map(|g| g.0), Some(3));
        assert!(ctx.services::<u8>().is_none());
        assert!(NodeCtx::new().services::<Gpu>().is_none());
    }
}
