//! Runs the bundled networks: a handful of operations over small images, written plainly.
//!
//! Both models are tiny (53,000 and a few thousand weights) and are run on small inputs, so plain
//! loops are fast enough: a few milliseconds for the face, microseconds for an eye.
//!
// ponytail: seven operations in scalar loops; a real runtime (tract, onnxruntime) if a model ever
// needs more than these or the loops show up in a profile.

use crate::onnx::{self, Graph, Node};

/// An image of numbers: `c` channels of `h` rows of `w`, channel after channel.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tensor {
    pub(crate) c: usize,
    pub(crate) h: usize,
    pub(crate) w: usize,
    pub(crate) data: Vec<f32>,
}

impl Tensor {
    pub(crate) fn zeros(c: usize, h: usize, w: usize) -> Tensor {
        Tensor {
            c,
            h,
            w,
            data: vec![0.; c * h * w],
        }
    }
}

/// A convolution's weights and shape.
struct Conv {
    /// `[out][in / group][kh][kw]`, flat.
    weight: Vec<f32>,
    bias: Vec<f32>,
    out: usize,
    /// Input channels each output channel reads: all of them, or one when the convolution is
    /// depthwise.
    per_group: usize,
    kh: usize,
    kw: usize,
    stride: usize,
    pad: usize,
    group: usize,
}

enum Op {
    Conv(Conv),
    Relu,
    Sigmoid,
    /// The largest of each `size` x `size` block, blocks `size` apart.
    MaxPool(usize),
    /// Every pixel doubled in both directions.
    Double,
    Add,
    /// The heads' `Transpose` and `Reshape` only reorder for the caller; here the caller reads
    /// channel, row, column as they are.
    Same,
}

struct Step {
    op: Op,
    inputs: [usize; 2],
    output: usize,
}

/// A loaded model.
pub(crate) struct Net {
    steps: Vec<Step>,
    /// How many values a run holds: the input, and one per step.
    slots: usize,
    outputs: Vec<usize>,
}

impl Net {
    /// Reads a model file. With `stop_before`, the first node of that kind ends the network and
    /// what it would have read is the result (the eye model ends in a softmax written out as
    /// `Exp`, `ReduceSum`, `Div`; its raw scores are more use).
    pub(crate) fn load(bytes: &[u8], stop_before: Option<&str>) -> Result<Net, String> {
        let graph = onnx::parse(bytes)?;
        let input = graph.inputs.first().ok_or("the model takes no input")?;
        let mut names = vec![input.clone()];
        let slot = |names: &Vec<String>, name: &str| {
            names
                .iter()
                .position(|n| n == name)
                .ok_or_else(|| format!("{name} is read before it is made"))
        };
        let mut steps = Vec::new();
        let mut outputs = None;
        for node in &graph.nodes {
            if stop_before == Some(node.op.as_str()) {
                outputs = Some(vec![slot(&names, &node.inputs[0])?]);
                break;
            }
            let op = op(node, &graph)?;
            let first = slot(&names, &node.inputs[0])?;
            let second = match op {
                Op::Add => slot(&names, &node.inputs[1])?,
                _ => first,
            };
            names.push(node.outputs[0].clone());
            steps.push(Step {
                op,
                inputs: [first, second],
                output: names.len() - 1,
            });
        }
        let outputs = match outputs {
            Some(outputs) => outputs,
            None => graph
                .outputs
                .iter()
                .map(|name| slot(&names, name))
                .collect::<Result<_, _>>()?,
        };
        Ok(Net {
            steps,
            slots: names.len(),
            outputs,
        })
    }

    /// Runs the network on `input` and returns its outputs, in the model's order.
    pub(crate) fn run(&self, input: Tensor) -> Vec<Tensor> {
        let mut values: Vec<Option<Tensor>> = (0..self.slots).map(|_| None).collect();
        values[0] = Some(input);
        for step in &self.steps {
            let a = values[step.inputs[0]]
                .as_ref()
                .expect("made by an earlier step");
            let out = match &step.op {
                Op::Conv(conv) => convolve(a, conv),
                Op::Relu => map(a, |v| v.max(0.)),
                Op::Sigmoid => map(a, |v| 1. / (1. + (-v).exp())),
                Op::MaxPool(size) => max_pool(a, *size),
                Op::Double => double(a),
                Op::Add => {
                    let b = values[step.inputs[1]]
                        .as_ref()
                        .expect("made by an earlier step");
                    add(a, b)
                }
                Op::Same => a.clone(),
            };
            values[step.output] = Some(out);
        }
        self.outputs
            .iter()
            .map(|slot| values[*slot].clone().expect("an output is made by a step"))
            .collect()
    }
}

/// One attribute that must be the same number in every direction (`strides = [2, 2]`).
fn square(node: &Node, name: &str, default: i64) -> Result<usize, String> {
    let Some(values) = node.ints.get(name) else {
        return Ok(default as usize);
    };
    if values.iter().any(|v| *v != values[0] || *v < 0) {
        return Err(format!("{} with {name} {values:?}", node.op));
    }
    Ok(values[0] as usize)
}

/// What a node does, with its weights.
fn op(node: &Node, graph: &Graph) -> Result<Op, String> {
    Ok(match node.op.as_str() {
        "Conv" => {
            let weight = graph
                .floats
                .get(node.inputs.get(1).ok_or("a convolution with no weights")?)
                .ok_or("a convolution whose weights are not in the file")?;
            let &[out, per_group, kh, kw] = weight.dims.as_slice() else {
                return Err(format!("convolution weights shaped {:?}", weight.dims));
            };
            if square(node, "dilations", 1)? != 1 {
                return Err("a dilated convolution".into());
            }
            let bias = match node.inputs.get(2).and_then(|name| graph.floats.get(name)) {
                Some(bias) => bias.data.clone(),
                None => vec![0.; out],
            };
            Op::Conv(Conv {
                weight: weight.data.clone(),
                bias,
                out,
                per_group,
                kh,
                kw,
                stride: square(node, "strides", 1)?,
                pad: square(node, "pads", 0)?,
                group: square(node, "group", 1)?,
            })
        }
        "Relu" => Op::Relu,
        "Sigmoid" => Op::Sigmoid,
        "MaxPool" => {
            let size = square(node, "kernel_shape", 0)?;
            if size == 0 || square(node, "strides", 1)? != size || square(node, "pads", 0)? != 0 {
                return Err("a max pool whose blocks overlap or are padded".into());
            }
            Op::MaxPool(size)
        }
        "Resize" => {
            let nearest = node.words.get("mode").is_some_and(|m| m == "nearest");
            let twice = node
                .inputs
                .iter()
                .filter_map(|name| graph.floats.get(name))
                .any(|scales| scales.data == [1., 1., 2., 2.]);
            if !nearest || !twice {
                return Err("a resize that is not nearest, times two".into());
            }
            Op::Double
        }
        "Add" => Op::Add,
        "Transpose" | "Reshape" => Op::Same,
        other => return Err(format!("the operation {other}")),
    })
}

fn map(a: &Tensor, f: impl Fn(f32) -> f32) -> Tensor {
    Tensor {
        data: a.data.iter().map(|v| f(*v)).collect(),
        ..*a
    }
}

fn add(a: &Tensor, b: &Tensor) -> Tensor {
    assert_eq!(
        (a.c, a.h, a.w),
        (b.c, b.h, b.w),
        "adding images of two sizes"
    );
    Tensor {
        data: a.data.iter().zip(&b.data).map(|(x, y)| x + y).collect(),
        ..*a
    }
}

fn double(a: &Tensor) -> Tensor {
    let mut out = Tensor::zeros(a.c, a.h * 2, a.w * 2);
    for c in 0..a.c {
        for y in 0..out.h {
            let from = &a.data[(c * a.h + y / 2) * a.w..][..a.w];
            let to = &mut out.data[(c * out.h + y) * out.w..][..out.w];
            for (x, v) in to.iter_mut().enumerate() {
                *v = from[x / 2];
            }
        }
    }
    out
}

fn max_pool(a: &Tensor, size: usize) -> Tensor {
    let mut out = Tensor::zeros(a.c, a.h / size, a.w / size);
    for c in 0..a.c {
        for y in 0..out.h {
            for x in 0..out.w {
                let mut best = f32::NEG_INFINITY;
                for dy in 0..size {
                    let row = &a.data[(c * a.h + y * size + dy) * a.w + x * size..][..size];
                    best = row.iter().fold(best, |m, v| m.max(*v));
                }
                out.data[(c * out.h + y) * out.w + x] = best;
            }
        }
    }
    out
}

/// The convolution, one weight at a time: each adds its multiple of a (shifted, strided) input
/// channel to an output channel. With stride 1 the inner loop is a plain run over two slices,
/// which the compiler turns into SIMD.
fn convolve(a: &Tensor, conv: &Conv) -> Tensor {
    assert_eq!(
        a.c,
        conv.per_group * conv.group,
        "channels into a convolution"
    );
    let (stride, pad) = (conv.stride, conv.pad);
    let oh = (a.h + 2 * pad - conv.kh) / stride + 1;
    let ow = (a.w + 2 * pad - conv.kw) / stride + 1;
    let mut out = Tensor::zeros(conv.out, oh, ow);
    let per_out = conv.out / conv.group;
    // A 1x1 convolution mixes whole channels: one run over each pair of planes.
    let pointwise = conv.kh == 1 && conv.kw == 1 && stride == 1 && pad == 0;
    for o in 0..conv.out {
        out.data[o * oh * ow..][..oh * ow].fill(conv.bias[o]);
        let first_in = (o / per_out) * conv.per_group;
        for i in 0..conv.per_group {
            if pointwise {
                let weight = conv.weight[o * conv.per_group + i];
                let from = &a.data[(first_in + i) * a.h * a.w..][..a.h * a.w];
                for (t, f) in out.data[o * oh * ow..][..oh * ow].iter_mut().zip(from) {
                    *t += weight * f;
                }
                continue;
            }
            for ky in 0..conv.kh {
                for kx in 0..conv.kw {
                    let weight =
                        conv.weight[((o * conv.per_group + i) * conv.kh + ky) * conv.kw + kx];
                    // The outputs whose input pixel for this weight is inside the picture: the
                    // padding is zeros, which add nothing.
                    let range = |k: usize, size: usize, outs: usize| {
                        let from = pad.saturating_sub(k).div_ceil(stride);
                        let to = match (size + pad).checked_sub(k + 1) {
                            Some(last) => (last / stride + 1).min(outs),
                            None => 0,
                        };
                        (from, to.max(from))
                    };
                    let (y0, y1) = range(ky, a.h, oh);
                    let (x0, x1) = range(kx, a.w, ow);
                    for y in y0..y1 {
                        let iy = y * stride + ky - pad;
                        let from = &a.data[((first_in + i) * a.h + iy) * a.w..][..a.w];
                        let to = &mut out.data[(o * oh + y) * ow..][x0..x1];
                        let start = x0 * stride + kx - pad;
                        if stride == 1 {
                            for (t, f) in to.iter_mut().zip(&from[start..]) {
                                *t += weight * f;
                            }
                        } else {
                            for (t, f) in to.iter_mut().zip(from[start..].iter().step_by(stride)) {
                                *t += weight * f;
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(c: usize, h: usize, w: usize) -> Tensor {
        Tensor {
            c,
            h,
            w,
            data: (0..c * h * w).map(|i| i as f32).collect(),
        }
    }

    #[test]
    fn a_padded_strided_convolution_matches_one_done_by_hand() {
        // 4x4 image 0..16, one 3x3 kernel of ones, stride 2, padding 1: each output is the sum of
        // the pixels under the kernel, the outside counting nothing.
        let conv = Conv {
            weight: vec![1.; 9],
            bias: vec![0.5],
            out: 1,
            per_group: 1,
            kh: 3,
            kw: 3,
            stride: 2,
            pad: 1,
            group: 1,
        };
        let out = convolve(&image(1, 4, 4), &conv);
        assert_eq!((out.h, out.w), (2, 2));
        // top-left: 0+1+4+5; top-right: 1+2+3+5+6+7; bottom-left: 4+5+8+9+12+13; bottom-right: 5..15.
        assert_eq!(out.data, [10.5, 24.5, 51.5, 90.5]);
    }

    #[test]
    fn a_depthwise_convolution_keeps_its_channels_apart() {
        let conv = Conv {
            weight: vec![2., 3.],
            bias: vec![0., 1.],
            out: 2,
            per_group: 1,
            kh: 1,
            kw: 1,
            stride: 1,
            pad: 0,
            group: 2,
        };
        let out = convolve(&image(2, 1, 2), &conv);
        assert_eq!(out.data, [0., 2., 7., 10.]);
    }

    #[test]
    fn pooling_and_doubling() {
        let pooled = max_pool(&image(1, 4, 4), 2);
        assert_eq!(pooled.data, [5., 7., 13., 15.]);
        let doubled = double(&pooled);
        assert_eq!((doubled.h, doubled.w), (4, 4));
        assert_eq!(doubled.data[..8], [5., 5., 7., 7., 5., 5., 7., 7.]);
    }
}
