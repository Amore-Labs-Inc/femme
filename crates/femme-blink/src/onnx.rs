//! The little of the ONNX file format that the bundled models use: the graph's nodes with their
//! integer attributes, and the float tensors that are its weights. Read straight from the
//! protobuf bytes, so the models stay the files their authors published.
//!
// ponytail: a reader for these two files, not for ONNX; an op or field they do not use is an error.

use std::collections::HashMap;

/// One operation of the graph.
pub(crate) struct Node {
    pub(crate) op: String,
    pub(crate) inputs: Vec<String>,
    pub(crate) outputs: Vec<String>,
    /// The attributes that are one integer or a list of them (`strides`, `group`, ...).
    pub(crate) ints: HashMap<String, Vec<i64>>,
    /// The attributes that are text (`mode`, ...).
    pub(crate) words: HashMap<String, String>,
}

/// A float tensor of the file: a weight, a bias, a table of scales.
pub(crate) struct Floats {
    pub(crate) dims: Vec<usize>,
    pub(crate) data: Vec<f32>,
}

/// A model file, as far as it is read.
pub(crate) struct Graph {
    pub(crate) nodes: Vec<Node>,
    pub(crate) floats: HashMap<String, Floats>,
    /// The tensors the graph is given: the picture, not the weights (which old exporters list too).
    pub(crate) inputs: Vec<String>,
    pub(crate) outputs: Vec<String>,
}

/// One field of a protobuf message.
enum Value<'a> {
    Int(u64),
    Bytes(&'a [u8]),
    Fixed32(u32),
}

/// The fields of a protobuf message, in the order they were written.
struct Fields<'a> {
    bytes: &'a [u8],
}

impl<'a> Fields<'a> {
    fn varint(&mut self) -> Result<u64, String> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self
                .bytes
                .split_first()
                .ok_or("the file ends in a number")?;
            self.bytes = rest;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err("a number longer than 64 bits".into())
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if n > self.bytes.len() {
            return Err("the file ends in a field".into());
        }
        let (head, rest) = self.bytes.split_at(n);
        self.bytes = rest;
        Ok(head)
    }

    /// The next field's number and value; `None` at the end of the message.
    fn next(&mut self) -> Result<Option<(u64, Value<'a>)>, String> {
        if self.bytes.is_empty() {
            return Ok(None);
        }
        let tag = self.varint()?;
        let value = match tag & 7 {
            0 => Value::Int(self.varint()?),
            1 => {
                self.take(8)?;
                Value::Int(0)
            }
            2 => {
                let n = self.varint()? as usize;
                Value::Bytes(self.take(n)?)
            }
            5 => {
                let b = self.take(4)?;
                Value::Fixed32(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            }
            other => return Err(format!("wire type {other}")),
        };
        Ok(Some((tag >> 3, value)))
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A repeated integer field: one value, or many packed into a byte string.
fn ints(into: &mut Vec<i64>, value: Value) -> Result<(), String> {
    match value {
        Value::Int(v) => into.push(v as i64),
        Value::Bytes(packed) => {
            let mut f = Fields { bytes: packed };
            while !f.bytes.is_empty() {
                into.push(f.varint()? as i64);
            }
        }
        Value::Fixed32(_) => return Err("an integer written as 32 bits".into()),
    }
    Ok(())
}

fn floats_le(bytes: &[u8]) -> Vec<f32> {
    let (fours, _) = bytes.as_chunks::<4>();
    fours.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

/// `TensorProto`: its name and, when its type is 32-bit float, its numbers.
fn tensor(bytes: &[u8]) -> Result<(String, Option<Floats>), String> {
    let (mut name, mut dims, mut kind, mut data) = (String::new(), Vec::new(), 0u64, Vec::new());
    let mut f = Fields { bytes };
    while let Some((field, value)) = f.next()? {
        match (field, value) {
            (1, v) => ints(&mut dims, v)?,
            (2, Value::Int(v)) => kind = v,
            (4, Value::Bytes(b)) | (9, Value::Bytes(b)) => data.extend(floats_le(b)),
            (4, Value::Fixed32(v)) => data.push(f32::from_bits(v)),
            (8, Value::Bytes(b)) => name = text(b),
            _ => {}
        }
    }
    // 1 is FLOAT; the int64 tables (reshape targets) are not needed.
    let floats = (kind == 1).then(|| Floats {
        dims: dims.iter().map(|d| *d as usize).collect(),
        data,
    });
    Ok((name, floats))
}

/// `NodeProto`.
fn node(bytes: &[u8]) -> Result<Node, String> {
    let mut node = Node {
        op: String::new(),
        inputs: Vec::new(),
        outputs: Vec::new(),
        ints: HashMap::new(),
        words: HashMap::new(),
    };
    let mut f = Fields { bytes };
    while let Some((field, value)) = f.next()? {
        match (field, value) {
            (1, Value::Bytes(b)) => node.inputs.push(text(b)),
            (2, Value::Bytes(b)) => node.outputs.push(text(b)),
            (4, Value::Bytes(b)) => node.op = text(b),
            (5, Value::Bytes(attribute)) => {
                let (mut name, mut list, mut word) = (String::new(), Vec::new(), None);
                let mut a = Fields { bytes: attribute };
                while let Some((field, value)) = a.next()? {
                    match (field, value) {
                        (1, Value::Bytes(b)) => name = text(b),
                        (3, v) | (8, v) => ints(&mut list, v)?,
                        (4, Value::Bytes(b)) => word = Some(text(b)),
                        _ => {}
                    }
                }
                if let Some(word) = word {
                    node.words.insert(name, word);
                } else if !list.is_empty() {
                    node.ints.insert(name, list);
                }
            }
            _ => {}
        }
    }
    Ok(node)
}

/// The name of a `ValueInfoProto`.
fn value_name(bytes: &[u8]) -> Result<String, String> {
    let mut f = Fields { bytes };
    while let Some((field, value)) = f.next()? {
        if let (1, Value::Bytes(b)) = (field, value) {
            return Ok(text(b));
        }
    }
    Ok(String::new())
}

/// Reads a model file.
pub(crate) fn parse(bytes: &[u8]) -> Result<Graph, String> {
    let mut graph = Graph {
        nodes: Vec::new(),
        floats: HashMap::new(),
        inputs: Vec::new(),
        outputs: Vec::new(),
    };
    // Every tensor stored in the file, whatever its type.
    let mut stored = Vec::new();
    let mut model = Fields { bytes };
    while let Some((field, value)) = model.next()? {
        // ModelProto.graph
        let (7, Value::Bytes(body)) = (field, value) else {
            continue;
        };
        let mut g = Fields { bytes: body };
        while let Some((field, value)) = g.next()? {
            match (field, value) {
                (1, Value::Bytes(b)) => graph.nodes.push(node(b)?),
                (5, Value::Bytes(b)) => {
                    let (name, floats) = tensor(b)?;
                    stored.push(name.clone());
                    if let Some(floats) = floats {
                        graph.floats.insert(name, floats);
                    }
                }
                (11, Value::Bytes(b)) => graph.inputs.push(value_name(b)?),
                (12, Value::Bytes(b)) => graph.outputs.push(value_name(b)?),
                _ => {}
            }
        }
    }
    if graph.nodes.is_empty() {
        return Err("no graph in the file".into());
    }
    graph.inputs.retain(|name| !stored.contains(name));
    Ok(graph)
}
