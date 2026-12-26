//! A `.tflite` graph as an ONNX one: the same weights, each operator as the ONNX operators that compute the same.
//!
//! - TensorFlow Lite keeps pictures as height × width × channels; ONNX's convolutions want channels first. Each such
//!   operator is wrapped in the two transposes (ONNX Runtime cancels the pairs that meet).
//! - Quantized weights become floats, except a large matrix, which stays 4 or 8 bits wide (`MatMulNBits`), so a
//!   language model keeps its size.
//! - A graph that computes on whole numbers (YAMNet) is computed on the real numbers they stand for, held to the
//!   range they can stand for.

use std::collections::{HashMap, HashSet};

use crate::consts::{self, Const, Quant, Sparsity, Values, transpose};
use crate::flat::Table;
use crate::onnx::{Attr, Dim, Graph};
use crate::{Error, Result, onnx};

/// A matrix with at least this many weights stays quantized.
const KEEP_QUANTIZED: usize = 1 << 16;
/// The run of weights one scale covers in a kept matrix.
const BLOCK: usize = 32;

/// A graph in the file: its name (`serving_default`, `decode`), and its inputs' and outputs' names in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub name: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

struct Tensor {
    shape: Vec<usize>,
    /// The dimensions that are free (they may differ from `shape` when the model runs).
    free: Vec<bool>,
    kind: i8,
    name: String,
    q: Quant,
    buffer: usize,
    sparsity: Option<Sparsity>,
}

struct Op<'a> {
    code: i32,
    custom: String,
    inputs: Vec<i32>,
    outputs: Vec<i32>,
    options: Option<Table<'a>>,
    custom_options: Vec<i32>,
}

struct Model<'a> {
    file: &'a [u8],
    root: Table<'a>,
    buffers: Vec<Table<'a>>,
}

fn bad(what: &str) -> Error {
    Error(format!("the model file is damaged: {what}"))
}

impl<'a> Model<'a> {
    fn open(file: &'a [u8]) -> Result<Model<'a>> {
        if file.get(4..8) != Some(b"TFL3") {
            return Err(Error("this isn't a TensorFlow Lite model".into()));
        }
        let root = Table::root(file)?;
        Ok(Model {
            file,
            root,
            buffers: root.vector(4)?.tables()?,
        })
    }

    fn data(&self, buffer: usize) -> Result<&'a [u8]> {
        let b = self
            .buffers
            .get(buffer)
            .ok_or_else(|| bad("a tensor's numbers are missing"))?;
        let (at, len) = (b.u64(1)? as usize, b.u64(2)? as usize);
        if at > 1 {
            // (a large file keeps them after its tables)
            return at
                .checked_add(len)
                .and_then(|end| self.file.get(at..end))
                .ok_or_else(|| bad("a tensor's numbers are missing"));
        }
        b.vector(0)?.bytes()
    }

    fn graph(&self, n: usize) -> Result<Table<'a>> {
        self.root
            .vector(2)?
            .tables()?
            .get(n)
            .copied()
            .ok_or_else(|| bad("a graph is missing"))
    }

    fn tensors(&self, graph: Table<'a>) -> Result<Vec<Tensor>> {
        graph
            .vector(0)?
            .tables()?
            .into_iter()
            .map(|t| {
                let shape: Vec<usize> = t
                    .ints(0)?
                    .into_iter()
                    .map(|d| usize::try_from(d).unwrap_or(1))
                    .collect();
                let signature = t.ints(7)?;
                let q = match t.table(4)? {
                    Some(q) => Quant {
                        scale: q.vector(2)?.floats()?,
                        zero: q.vector(3)?.longs()?,
                        axis: usize::try_from(q.i32(6, 0)?).unwrap_or(0),
                    },
                    None => Quant::default(),
                };
                Ok(Tensor {
                    free: (0..shape.len())
                        .map(|i| signature.get(i).is_some_and(|d| *d < 0))
                        .collect(),
                    shape,
                    kind: t.i8(1)?,
                    name: t.text(3)?,
                    q,
                    buffer: t.u32(2, 0)? as usize,
                    sparsity: t.table(6)?.map(Sparsity::read).transpose()?,
                })
            })
            .collect()
    }

    fn ops(&self, graph: Table<'a>) -> Result<Vec<Op<'a>>> {
        let codes = self.root.vector(1)?.tables()?;
        graph
            .vector(3)?
            .tables()?
            .into_iter()
            .map(|o| {
                let c = codes
                    .get(o.u32(0, 0)? as usize)
                    .ok_or_else(|| bad("an operator has no kind"))?;
                Ok(Op {
                    code: c.i32(3, 0)?.max(i32::from(c.i8(0)?)),
                    custom: c.text(1)?,
                    inputs: o.ints(1)?,
                    outputs: o.ints(2)?,
                    options: o.table(4)?,
                    custom_options: o
                        .vector(5)?
                        .bytes()?
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|c| i32::from_le_bytes(*c))
                        .collect(),
                })
            })
            .collect()
    }
}

/// `serving_default_images:0` as `images`.
fn plain(name: &str) -> &str {
    let n = name.strip_prefix("serving_default_").unwrap_or(name);
    n.split_once(':').map_or(n, |(n, _)| n)
}

/// Each graph's input and output tensors with the names they are given: the signature's, or the tensors' own.
type Named = Vec<(usize, String)>;

fn ends(m: &Model<'_>, n: usize) -> Result<(String, Named, Named)> {
    let g = m.graph(n)?;
    let tensors = m.tensors(g)?;
    let mut key = String::new();
    let mut names: [HashMap<usize, String>; 2] = [HashMap::new(), HashMap::new()];
    for s in m.root.vector(7)?.tables()? {
        if s.u32(4, 0)? as usize == n {
            key = s.text(2)?;
            for (side, names) in names.iter_mut().enumerate() {
                for t in s.vector(side)?.tables()? {
                    names.insert(t.u32(1, 0)? as usize, t.text(0)?);
                }
            }
        }
    }
    let side = |field: usize, names: &HashMap<usize, String>| -> Result<Named> {
        let mut used = HashSet::new();
        g.ints(field)?
            .into_iter()
            .map(|t| {
                let t = usize::try_from(t).map_err(|_| bad("an input is missing"))?;
                let own = tensors.get(t).ok_or_else(|| bad("an input is missing"))?;
                let mut name = names
                    .get(&t)
                    .cloned()
                    .unwrap_or_else(|| plain(&own.name).to_string());
                if !used.insert(name.clone()) {
                    name = format!("{name}#{t}");
                    used.insert(name.clone());
                }
                Ok((t, name))
            })
            .collect()
    };
    let (inputs, mut outputs) = (side(1, &names[0])?, side(2, &names[1])?);
    // (ONNX wants every name once: what a model takes in and gives back changed is `x` going in, `x/next` coming out)
    for (_, name) in &mut outputs {
        if inputs.iter().any(|(_, i)| i == name) {
            name.push_str("/next");
        }
    }
    Ok((key, inputs, outputs))
}

/// The graphs a `.tflite` file holds, in order.
pub fn signatures(file: &[u8]) -> Result<Vec<Signature>> {
    let m = Model::open(file)?;
    (0..m.root.vector(2)?.len)
        .map(|n| {
            let (name, inputs, outputs) = ends(&m, n)?;
            let names = |v: Named| v.into_iter().map(|(_, n)| n).collect();
            Ok(Signature {
                name,
                inputs: names(inputs),
                outputs: names(outputs),
            })
        })
        .collect()
}

/// Graph `n` of a `.tflite` file as an ONNX model's bytes, its inputs and outputs named as [`signatures`] says.
pub fn to_onnx(file: &[u8], n: usize) -> Result<Vec<u8>> {
    let m = Model::open(file)?;
    let graph = m.graph(n)?;
    let (_, inputs, outputs) = ends(&m, n)?;
    let mut c = Converter {
        tensors: m.tensors(graph)?,
        model: m,
        g: Graph::default(),
        consts: HashMap::new(),
        names: HashMap::new(),
        stored: HashMap::new(),
        computed: HashSet::new(),
    };
    let ops = c.model.ops(graph)?;
    for (t, name) in &inputs {
        let (kind, dims) = c.port(*t)?;
        c.g.input(name, kind, &dims);
        c.names.insert(*t, name.clone());
        c.computed.insert(*t);
    }
    for op in &ops {
        for o in &op.outputs {
            if let Ok(o) = usize::try_from(*o) {
                c.computed.insert(o);
            }
        }
    }
    for op in &ops {
        c.op(op)?;
    }
    for (t, name) in &outputs {
        let from = c.name(*t)?;
        c.g.node("", "Identity", &[&from], &[name], &[]);
        let (kind, dims) = c.port(*t)?;
        c.g.output(name, kind, &dims);
    }
    Ok(c.g.finish())
}

struct Converter<'a> {
    model: Model<'a>,
    tensors: Vec<Tensor>,
    g: Graph,
    /// Stored tensors read so far, and those worked out while converting (widened, filled in).
    consts: HashMap<usize, Const>,
    /// What each tensor is called in the ONNX graph.
    names: HashMap<usize, String>,
    /// Stored tensors already written out, by tensor and form.
    stored: HashMap<(usize, &'static str), String>,
    /// Tensors an operator (or the caller) gives: not stored ones.
    computed: HashSet<usize>,
}

const NHWC_NCHW: [i64; 4] = [0, 3, 1, 2];
const NCHW_NHWC: [i64; 4] = [0, 2, 3, 1];

fn perm(p: &[i64]) -> (&'static str, Attr) {
    ("perm", Attr::Ints(p.to_vec()))
}

/// TensorFlow's SAME padding: how much before and after.
fn same(size: usize, kernel: usize, stride: usize, dilation: usize) -> (i64, i64) {
    let reach = (kernel - 1) * dilation + 1;
    let out = size.div_ceil(stride);
    let total = ((out - 1) * stride + reach).saturating_sub(size);
    ((total / 2) as i64, (total - total / 2) as i64)
}

impl<'a> Converter<'a> {
    fn tensor(&self, t: usize) -> Result<&Tensor> {
        self.tensors
            .get(t)
            .ok_or_else(|| bad("a tensor is missing"))
    }

    /// Whether a tensor's whole numbers stand for real ones (they are computed as floats here).
    fn quantized(&self, t: usize) -> Result<bool> {
        let t = self.tensor(t)?;
        Ok(!t.q.scale.is_empty() && matches!(t.kind, consts::I8 | consts::U8 | consts::I16))
    }

    fn port(&self, t: usize) -> Result<(i32, Vec<Dim>)> {
        let quantized = self.quantized(t)?;
        let own = self.tensor(t)?;
        let kind = if quantized {
            onnx::FLOAT
        } else {
            element(own.kind)?
        };
        let dims = own
            .shape
            .iter()
            .zip(&own.free)
            .enumerate()
            .map(|(i, (d, free))| {
                if *free {
                    Dim::Free(format!("t{t}_{i}"))
                } else {
                    Dim::Fixed(*d as i64)
                }
            })
            .collect();
        Ok((kind, dims))
    }

    /// The stored tensor `t`, None when it is computed.
    fn constant(&mut self, t: usize) -> Result<Option<&Const>> {
        if !self.consts.contains_key(&t) {
            if self.computed.contains(&t) {
                return Ok(None);
            }
            let own = self.tensor(t)?;
            let raw = self.model.data(own.buffer)?;
            if raw.is_empty() && consts::count(&own.shape) > 0 {
                return Err(bad("a stored tensor is empty"));
            }
            let c = if let Some(s) = &own.sparsity {
                let given = raw.len() * 8
                    / match own.kind {
                        consts::F32 => 32,
                        consts::F16 => 16,
                        _ => 8,
                    };
                let c = Const::read(own.kind, vec![given], raw, Quant::default())?;
                Const {
                    shape: own.shape.clone(),
                    kind: consts::F32,
                    values: Values::Floats(s.fill(&own.shape, &c.floats()?)?),
                }
            } else {
                Const::read(own.kind, own.shape.clone(), raw, own.q.clone())?
            };
            self.consts.insert(t, c);
        }
        Ok(self.consts.get(&t))
    }

    fn need(&mut self, t: usize, what: &str) -> Result<Const> {
        self.constant(t)?.cloned().ok_or_else(|| {
            Error(format!(
                "Fusion can't run this model: its {what} change while it runs"
            ))
        })
    }

    /// The tensor's name in the graph, a stored one written out the first time.
    fn name(&mut self, t: usize) -> Result<String> {
        if let Some(n) = self.names.get(&t) {
            return Ok(n.clone());
        }
        let Some(c) = self.constant(t)? else {
            let own = self.tensor(t)?;
            return Err(bad(&format!(
                "an operator uses {t} ({}), which nothing has made yet",
                own.name
            )));
        };
        let dims: Vec<i64> = c.shape.iter().map(|d| *d as i64).collect();
        let (kind, raw): (i32, Vec<u8>) = match &c.values {
            Values::Ints(v) if c.kind == consts::I64 => (
                onnx::INT64,
                v.iter().flat_map(|x| x.to_le_bytes()).collect(),
            ),
            Values::Ints(v) => (
                onnx::INT32,
                v.iter().flat_map(|x| (*x as i32).to_le_bytes()).collect(),
            ),
            Values::Bools(v) => (onnx::BOOL, v.clone()),
            _ => (
                onnx::FLOAT,
                c.floats()?.iter().flat_map(|x| x.to_le_bytes()).collect(),
            ),
        };
        let name = format!("c{t}");
        self.g.initializer(&name, kind, &dims, &raw);
        self.names.insert(t, name.clone());
        Ok(name)
    }

    /// The tensor as ONNX's shapes and positions are given: a list of 64-bit numbers.
    fn longs(&mut self, t: usize) -> Result<String> {
        if let Some(n) = self.stored.get(&(t, "longs")) {
            return Ok(n.clone());
        }
        let name = if let Some(c) = self.constant(t)? {
            let v = c.ints()?;
            self.g.longs(&v)
        } else {
            let n = self.name(t)?;
            let n = self
                .g
                .op("Cast", &[&n], &[("to", Attr::Int(i64::from(onnx::INT64)))]);
            let one = self.g.longs(&[-1]);
            self.g.op("Reshape", &[&n, &one], &[])
        };
        self.stored.insert((t, "longs"), name.clone());
        Ok(name)
    }

    /// Stored weights with their dimensions in another order, written out.
    fn weights(&mut self, t: usize, order: &[usize], form: &'static str) -> Result<String> {
        if let Some(n) = self.stored.get(&(t, form)) {
            return Ok(n.clone());
        }
        let c = self.need(t, "weights")?;
        let (v, shape) = transpose(&c.floats()?, &c.shape, order);
        let dims: Vec<i64> = shape.iter().map(|d| *d as i64).collect();
        let n = self.g.floats(&dims, &v);
        self.stored.insert((t, form), n.clone());
        Ok(n)
    }

    /// Gives tensor `t` the value `name`, after the activation fused to its operator, held to the range its
    /// quantized form can stand for.
    fn done(&mut self, t: usize, name: String, activation: i8) -> Result<()> {
        let mut name = match activation {
            0 => name,
            1 => self.g.op("Relu", &[&name], &[]),
            2 => self.clip(&name, -1.0, 1.0),
            3 => self.clip(&name, 0.0, 6.0),
            4 => self.g.op("Tanh", &[&name], &[]),
            n => {
                return Err(Error(format!(
                    "Fusion can't run this model: it uses activation {n}"
                )));
            }
        };
        if self.quantized(t)? {
            let own = self.tensor(t)?;
            let (lo, hi) = match own.kind {
                consts::U8 => (0i64, 255i64),
                consts::I16 => (-32768, 32767),
                _ => (-128, 127),
            };
            let (s, z) = (own.q.scale[0], own.q.zero.first().copied().unwrap_or(0));
            name = self.clip(&name, s * (lo - z) as f32, s * (hi - z) as f32);
        }
        self.names.insert(t, name);
        Ok(())
    }

    fn clip(&mut self, name: &str, lo: f32, hi: f32) -> String {
        let (lo, hi) = (self.g.floats(&[], &[lo]), self.g.floats(&[], &[hi]));
        self.g.op("Clip", &[name, &lo, &hi], &[])
    }

    fn channels_first(&mut self, name: &str) -> String {
        self.g.op("Transpose", &[name], &[perm(&NHWC_NCHW)])
    }

    fn channels_last(&mut self, name: &str) -> String {
        self.g.op("Transpose", &[name], &[perm(&NCHW_NHWC)])
    }

    /// Height and width of a picture tensor, which must be fixed.
    fn side(&self, t: usize) -> Result<(usize, usize)> {
        let own = self.tensor(t)?;
        match (own.shape.as_slice(), own.free.as_slice()) {
            ([_, h, w, _], [_, false, false, _]) => Ok((*h, *w)),
            _ => Err(Error(
                "Fusion can't run this model: a picture inside it has no fixed size".into(),
            )),
        }
    }

    fn op(&mut self, op: &Op<'a>) -> Result<()> {
        let input = |i: usize| -> Result<usize> {
            op.inputs
                .get(i)
                .and_then(|t| usize::try_from(*t).ok())
                .ok_or_else(|| bad("an operator misses an input"))
        };
        let has = |i: usize| op.inputs.get(i).is_some_and(|t| *t >= 0);
        let out = op
            .outputs
            .first()
            .and_then(|t| usize::try_from(*t).ok())
            .ok_or_else(|| bad("an operator gives nothing"))?;
        let int = |id: usize, d: i32| op.options.map_or(Ok(d), |o| o.i32(id, d));
        let byte = |id: usize| op.options.map_or(Ok(0), |o| o.i8(id));
        let yes = |id: usize| op.options.map_or(Ok(false), |o| o.bool(id));

        // one input, one ONNX operator
        let simple = match op.code {
            8 => Some("Floor"),
            14 => Some("Sigmoid"),
            19 => Some("Relu"),
            28 => Some("Tanh"),
            47 => Some("Exp"),
            59 => Some("Neg"),
            66 => Some("Sin"),
            73 => Some("Log"),
            75 => Some("Sqrt"),
            87 => Some("Not"),
            101 => Some("Abs"),
            108 => Some("Cos"),
            117 => Some("HardSwish"),
            158 => Some("Sign"),
            _ => None,
        };
        if let Some(name) = simple {
            let x = self.name(input(0)?)?;
            let y = self.g.op(name, &[&x], &[]);
            return self.done(out, y, 0);
        }
        // two inputs, one ONNX operator, and whether an activation may be fused
        let pair = match op.code {
            0 => Some(("Add", true)),
            18 => Some(("Mul", true)),
            41 => Some(("Sub", true)),
            42 => Some(("Div", true)),
            54 => Some(("PRelu", false)),
            55 => Some(("Max", false)),
            57 => Some(("Min", false)),
            58 => Some(("Less", false)),
            61 => Some(("Greater", false)),
            62 => Some(("GreaterOrEqual", false)),
            63 => Some(("LessOrEqual", false)),
            71 => Some(("Equal", false)),
            78 => Some(("Pow", false)),
            84 => Some(("Or", false)),
            86 => Some(("And", false)),
            _ => None,
        };
        if let Some((name, fused)) = pair {
            let (a, b) = (self.name(input(0)?)?, self.name(input(1)?)?);
            let y = self.g.op(name, &[&a, &b], &[]);
            return self.done(out, y, if fused { byte(0)? } else { 0 });
        }

        match op.code {
            // the same numbers in another form: floats here either way
            6 | 114 | 124 => {
                let t = input(0)?;
                if let Some(c) = self.constant(t)? {
                    let c = Const {
                        shape: c.shape.clone(),
                        kind: consts::F32,
                        values: Values::Floats(c.floats()?),
                    };
                    self.computed.remove(&out);
                    self.consts.insert(out, c);
                    return Ok(());
                }
                let x = self.name(t)?;
                self.done(out, x, 0)
            }
            20 | 21 => {
                let x = self.name(input(0)?)?;
                self.done(out, x, if op.code == 20 { 2 } else { 3 })
            }
            72 => {
                let (a, b) = (self.name(input(0)?)?, self.name(input(1)?)?);
                let y = self.g.op("Equal", &[&a, &b], &[]);
                let y = self.g.op("Not", &[&y], &[]);
                self.done(out, y, 0)
            }
            76 => {
                let x = self.name(input(0)?)?;
                let y = self.g.op("Sqrt", &[&x], &[]);
                let y = self.g.op("Reciprocal", &[&y], &[]);
                self.done(out, y, 0)
            }
            92 => {
                let x = self.name(input(0)?)?;
                let y = self.g.op("Mul", &[&x, &x], &[]);
                self.done(out, y, 0)
            }
            99 => {
                let (a, b) = (self.name(input(0)?)?, self.name(input(1)?)?);
                let d = self.g.op("Sub", &[&a, &b], &[]);
                let y = self.g.op("Mul", &[&d, &d], &[]);
                self.done(out, y, 0)
            }
            98 => {
                let x = self.name(input(0)?)?;
                let alpha = op.options.map_or(Ok(0.0), |o| o.f32(0, 0.0))?;
                let y = self
                    .g
                    .op("LeakyRelu", &[&x], &[("alpha", Attr::Float(alpha))]);
                self.done(out, y, 0)
            }
            150 => {
                let x = self.name(input(0)?)?;
                let how = if yes(0)? { "tanh" } else { "none" };
                let y = self
                    .g
                    .op("Gelu", &[&x], &[("approximate", Attr::Text(how))]);
                self.done(out, y, 0)
            }
            64 | 123 => {
                let (c, a, b) = (
                    self.name(input(0)?)?,
                    self.name(input(1)?)?,
                    self.name(input(2)?)?,
                );
                let y = self.g.op("Where", &[&c, &a, &b], &[]);
                self.done(out, y, 0)
            }
            25 => {
                let mut x = self.name(input(0)?)?;
                let beta = op.options.map_or(Ok(1.0), |o| o.f32(0, 0.0))?;
                if (beta - 1.0).abs() > 1e-6 {
                    let b = self.g.floats(&[], &[beta]);
                    x = self.g.op("Mul", &[&x, &b], &[]);
                }
                let y = self.g.op("Softmax", &[&x], &[("axis", Attr::Int(-1))]);
                self.done(out, y, 0)
            }
            53 => {
                let x = self.name(input(0)?)?;
                let to = element(self.tensor(out)?.kind)?;
                let y = self
                    .g
                    .op("Cast", &[&x], &[("to", Attr::Int(i64::from(to)))]);
                self.done(out, y, 0)
            }
            2 => {
                let mut names = Vec::new();
                for i in 0..op.inputs.len() {
                    names.push(self.name(input(i)?)?);
                }
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                let axis = i64::from(int(0, 0)?);
                let y = self.g.op("Concat", &names, &[("axis", Attr::Int(axis))]);
                self.done(out, y, byte(1)?)
            }
            83 => {
                let axis = i64::from(int(1, 0)?);
                let at = self.g.longs(&[axis]);
                let mut names = Vec::new();
                for i in 0..op.inputs.len() {
                    let x = self.name(input(i)?)?;
                    names.push(self.g.op("Unsqueeze", &[&x, &at], &[]));
                }
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                let y = self.g.op("Concat", &names, &[("axis", Attr::Int(axis))]);
                self.done(out, y, 0)
            }
            88 => {
                let x = self.name(input(0)?)?;
                let axis = i64::from(int(1, 0)?);
                for (i, o) in op.outputs.iter().enumerate() {
                    let i = self.scalar(i as i64);
                    let y = self.g.op("Gather", &[&x, &i], &[("axis", Attr::Int(axis))]);
                    let o = usize::try_from(*o).map_err(|_| bad("an output is missing"))?;
                    self.done(o, y, 0)?;
                }
                Ok(())
            }
            49 => {
                let axis = self.need(input(0)?, "axes")?.ints()?;
                let axis = *axis.first().ok_or_else(|| bad("a split has no axis"))?;
                let x = self.name(input(1)?)?;
                let outs: Vec<String> = op.outputs.iter().map(|_| self.g.fresh()).collect();
                let names: Vec<&str> = outs.iter().map(String::as_str).collect();
                self.g.node(
                    "",
                    "Split",
                    &[&x],
                    &names,
                    &[
                        ("axis", Attr::Int(axis)),
                        ("num_outputs", Attr::Int(outs.len() as i64)),
                    ],
                );
                for (o, name) in op.outputs.iter().zip(outs) {
                    let o = usize::try_from(*o).map_err(|_| bad("an output is missing"))?;
                    self.done(o, name, 0)?;
                }
                Ok(())
            }
            // a spectrum's two halves, each on its own
            22 if self.stored.contains_key(&(input(0)?, "real")) => {
                let own: Vec<i64> = self.tensor(out)?.shape.iter().map(|d| *d as i64).collect();
                let to = self.g.longs(&own);
                for form in ["real", "imaginary"] {
                    if let Some(x) = self.stored.get(&(input(0)?, form)).cloned() {
                        let y = self.g.op("Reshape", &[&x, &to], &[]);
                        self.stored.insert((out, form), y);
                    }
                }
                Ok(())
            }
            22 => {
                let x = self.name(input(0)?)?;
                let own = self.tensor(out)?;
                let to = if !own.free.contains(&true) && !has(1) {
                    let v: Vec<i64> = own.shape.iter().map(|d| *d as i64).collect();
                    self.g.longs(&v)
                } else if has(1) {
                    self.longs(input(1)?)?
                } else {
                    let v = op.options.map_or(Ok(Vec::new()), |o| o.ints(0))?;
                    let v: Vec<i64> = v.into_iter().map(i64::from).collect();
                    self.g.longs(&v)
                };
                let y = self.g.op("Reshape", &[&x, &to], &[]);
                self.done(out, y, 0)
            }
            43 => {
                let x = self.name(input(0)?)?;
                let axes = op.options.map_or(Ok(Vec::new()), |o| o.ints(0))?;
                let y = if axes.is_empty() {
                    self.g.op("Squeeze", &[&x], &[])
                } else {
                    let v: Vec<i64> = axes.into_iter().map(i64::from).collect();
                    let a = self.g.longs(&v);
                    self.g.op("Squeeze", &[&x, &a], &[])
                };
                self.done(out, y, 0)
            }
            70 => {
                let x = self.name(input(0)?)?;
                let axes = self.longs(input(1)?)?;
                let y = self.g.op("Unsqueeze", &[&x, &axes], &[]);
                self.done(out, y, 0)
            }
            39 => {
                let x = self.name(input(0)?)?;
                let p = self.need(input(1)?, "axes")?.ints()?;
                let y = self.g.op("Transpose", &[&x], &[perm(&p)]);
                self.done(out, y, 0)
            }
            130 => {
                let x = self.name(input(0)?)?;
                let to = self.longs(input(1)?)?;
                let y = self.g.op("Expand", &[&x, &to], &[]);
                self.done(out, y, 0)
            }
            77 => {
                let x = self.name(input(0)?)?;
                let y = self.g.op("Shape", &[&x], &[]);
                let to = element(self.tensor(out)?.kind)?;
                let y = self
                    .g
                    .op("Cast", &[&y], &[("to", Attr::Int(i64::from(to)))]);
                self.done(out, y, 0)
            }
            96 => {
                let mut v = Vec::new();
                for i in 0..3 {
                    // (Range wants bare numbers, whatever the model gives)
                    let n = self.name(input(i)?)?;
                    let none = self.g.longs(&[]);
                    v.push(self.g.op("Reshape", &[&n, &none], &[]));
                }
                let y = self.g.op("Range", &[&v[0], &v[1], &v[2]], &[]);
                self.done(out, y, 0)
            }
            34 => {
                let x = self.name(input(0)?)?;
                let p = self.need(input(1)?, "margins")?.ints()?;
                let n = p.len() / 2;
                let pads: Vec<i64> = (0..n)
                    .map(|i| p[2 * i])
                    .chain((0..n).map(|i| p[2 * i + 1]))
                    .collect();
                let pads = self.g.longs(&pads);
                let y = self.g.op("Pad", &[&x, &pads], &[]);
                self.done(out, y, 0)
            }
            40 | 74 | 82 | 89 => {
                let name = match op.code {
                    40 => "ReduceMean",
                    74 => "ReduceSum",
                    82 => "ReduceMax",
                    _ => "ReduceMin",
                };
                let x = self.name(input(0)?)?;
                let axes = self.longs(input(1)?)?;
                let keep = i64::from(yes(0)?);
                let y = self
                    .g
                    .op(name, &[&x, &axes], &[("keepdims", Attr::Int(keep))]);
                self.done(out, y, 0)
            }
            36 => {
                let (x, i) = (self.name(input(0)?)?, self.name(input(1)?)?);
                if int(1, 0)? != 0 {
                    return Err(Error(
                        "Fusion can't run this model: it gathers in batches".into(),
                    ));
                }
                let axis = i64::from(int(0, 0)?);
                let y = self.g.op("Gather", &[&x, &i], &[("axis", Attr::Int(axis))]);
                self.done(out, y, 0)
            }
            7 => self.lookup(input(0)?, input(1)?, out),
            65 => self.slice(input(0)?, input(1)?, input(2)?, out),
            45 => self.strided_slice(op, input(0)?, [input(1)?, input(2)?, input(3)?], out),
            151 => self.put_slice(input(0)?, input(1)?, input(2)?, out),
            126 => {
                let mut names = Vec::new();
                for i in 0..2 {
                    let t = input(i)?;
                    let mut n = self.name(t)?;
                    if yes(i)? {
                        let rank = self.tensor(t)?.shape.len() as i64;
                        let mut p: Vec<i64> = (0..rank).collect();
                        let last = p.len() - 1;
                        p.swap(last, last - 1);
                        n = self.g.op("Transpose", &[&n], &[perm(&p)]);
                    }
                    names.push(n);
                }
                let y = self.g.op("MatMul", &[&names[0], &names[1]], &[]);
                self.done(out, y, 0)
            }
            9 => self.dense(op, input(0)?, input(1)?, has(2), out),
            3 | 4 => self.convolution(op, out),
            67 => {
                let t = input(2)?;
                let stride = (int(2, 1)?, int(1, 1)?);
                let bias = if has(3) { Some(input(3)?) } else { None };
                self.up_convolution(t, input(1)?, bias, stride, byte(0)? == 0, out, byte(3)?)
            }
            1 | 17 => {
                let t = input(0)?;
                let size = self.side(t).ok();
                let (sw, sh) = (int(1, 1)? as usize, int(2, 1)? as usize);
                let (kw, kh) = (int(3, 1)? as usize, int(4, 1)? as usize);
                let attrs = pool([kh, kw], [sh, sw], byte(0)? == 0, size);
                let x = self.name(t)?;
                let x = self.channels_first(&x);
                let name = if op.code == 1 {
                    "AveragePool"
                } else {
                    "MaxPool"
                };
                let y = self.g.op(name, &[&x], &attrs);
                let y = self.channels_last(&y);
                self.done(out, y, byte(5)?)
            }
            23 | 97 => {
                let first = if op.code == 23 { 2 } else { 0 };
                let (corners, centres) = (yes(first)?, yes(first + 1)?);
                let (h, w) = self.side(out)?;
                let channels = *self
                    .tensor(input(0)?)?
                    .shape
                    .last()
                    .ok_or_else(|| bad("a picture has no channels"))?;
                let x = self.name(input(0)?)?;
                let x = self.channels_first(&x);
                let sizes = self.g.longs(&[1, channels as i64, h as i64, w as i64]);
                let grid = if corners {
                    "align_corners"
                } else if centres {
                    "half_pixel"
                } else {
                    "asymmetric"
                };
                let mut attrs = vec![
                    ("coordinate_transformation_mode", Attr::Text(grid)),
                    (
                        "mode",
                        Attr::Text(if op.code == 23 { "linear" } else { "nearest" }),
                    ),
                ];
                if op.code == 97 {
                    let round = if corners || centres {
                        "round_prefer_ceil"
                    } else {
                        "floor"
                    };
                    attrs.push(("nearest_mode", Attr::Text(round)));
                }
                let y = self.g.op("Resize", &[&x, "", "", &sizes], &attrs);
                let y = self.channels_last(&y);
                self.done(out, y, 0)
            }
            5 => {
                let x = self.name(input(0)?)?;
                let x = self.channels_first(&x);
                let block = i64::from(int(0, 1)?);
                let y = self.g.op(
                    "DepthToSpace",
                    &[&x],
                    &[("blocksize", Attr::Int(block)), ("mode", Attr::Text("DCR"))],
                );
                let y = self.channels_last(&y);
                self.done(out, y, 0)
            }
            131 => self.fourier(input(0)?, input(1)?, out),
            135 => {
                let t = input(0)?;
                let half = |c: &Self, form| {
                    c.stored
                        .get(&(t, form))
                        .cloned()
                        .ok_or_else(|| bad("a spectrum is missing"))
                };
                let (re, im) = (half(self, "real")?, half(self, "imaginary")?);
                let re = self.g.op("Mul", &[&re, &re], &[]);
                let im = self.g.op("Mul", &[&im, &im], &[]);
                let y = self.g.op("Add", &[&re, &im], &[]);
                let y = self.g.op("Sqrt", &[&y], &[]);
                self.done(out, y, 0)
            }
            32 => self.custom(op, out),
            n => Err(Error(format!(
                "Fusion can't run this model: it uses LiteRT operator {n}, which Fusion doesn't know"
            ))),
        }
    }

    fn scalar(&mut self, v: i64) -> String {
        let name = self.g.fresh();
        self.g
            .initializer(&name, onnx::INT64, &[], &v.to_le_bytes());
        name
    }

    /// MediaPipe's own operators.
    fn custom(&mut self, op: &Op<'a>, out: usize) -> Result<()> {
        let input = |i: usize| -> Result<usize> {
            op.inputs
                .get(i)
                .and_then(|t| usize::try_from(*t).ok())
                .ok_or_else(|| bad("an operator misses an input"))
        };
        let option = |i: usize| {
            op.custom_options
                .get(i)
                .copied()
                .filter(|v| *v > 0)
                .ok_or_else(|| bad("an operator misses its settings"))
        };
        // (their settings are the C structs TfLiteTransposeConvParams and TfLitePoolParams: padding 1 is SAME)
        let padded = op.custom_options.first() == Some(&1);
        match op.custom.as_str() {
            "Convolution2DTransposeBias" => {
                let stride = (option(2)?, option(1)?);
                self.up_convolution(
                    input(0)?,
                    input(1)?,
                    Some(input(2)?),
                    stride,
                    padded,
                    out,
                    0,
                )
            }
            "MaxPoolingWithArgmax2D" => {
                let t = input(0)?;
                let (sw, sh) = (option(1)? as usize, option(2)? as usize);
                let (kw, kh) = (option(3)? as usize, option(4)? as usize);
                let size = self.side(t).ok();
                let attrs = pool([kh, kw], [sh, sw], padded, size);
                let x = self.name(t)?;
                let x = self.channels_first(&x);
                let (y, i) = (self.g.fresh(), self.g.fresh());
                self.g.node("", "MaxPool", &[&x], &[&y, &i], &attrs);
                let y = self.channels_last(&y);
                self.done(out, y, 0)?;
                // where each highest value was: only MaxUnpooling2D reads it, in ONNX's own numbering
                let at = op
                    .outputs
                    .get(1)
                    .and_then(|t| usize::try_from(*t).ok())
                    .ok_or_else(|| bad("an operator misses an output"))?;
                self.names.insert(at, i);
                Ok(())
            }
            "MaxUnpooling2D" => {
                let (x, i) = (self.name(input(0)?)?, self.name(input(1)?)?);
                let x = self.channels_first(&x);
                let own = self.tensor(out)?.shape.clone();
                let [n, h, w, c] = own[..] else {
                    return Err(bad("a picture has no size"));
                };
                let size = self.g.longs(&[n as i64, c as i64, h as i64, w as i64]);
                let (sw, sh) = (i64::from(option(1)?), i64::from(option(2)?));
                let (kw, kh) = (i64::from(option(3)?), i64::from(option(4)?));
                let y = self.g.op(
                    "MaxUnpool",
                    &[&x, &i, &size],
                    &[
                        ("kernel_shape", Attr::Ints(vec![kh, kw])),
                        ("strides", Attr::Ints(vec![sh, sw])),
                    ],
                );
                let y = self.channels_last(&y);
                self.done(out, y, 0)
            }
            other => Err(Error(format!(
                "Fusion can't run this model: it uses {other}, an operator Fusion doesn't know"
            ))),
        }
    }

    fn convolution(&mut self, op: &Op<'a>, out: usize) -> Result<()> {
        let depthwise = op.code == 4;
        let o = op
            .options
            .ok_or_else(|| bad("a convolution has no settings"))?;
        let at = |i: usize| op.inputs.get(i).and_then(|t| usize::try_from(*t).ok());
        let (Some(t), Some(w)) = (at(0), at(1)) else {
            return Err(bad("a convolution misses an input"));
        };
        let own = self.tensor(w)?.shape.clone();
        let [a, kh, kw, b] = own[..] else {
            return Err(bad("a convolution's weights have no size"));
        };
        let channels = *self
            .tensor(t)?
            .shape
            .last()
            .ok_or_else(|| bad("a picture has no channels"))?;
        let (weights, groups) = if depthwise {
            if a != 1 {
                return Err(bad("a convolution's weights don't fit"));
            }
            (self.weights(w, &[3, 0, 1, 2], "depthwise")?, channels)
        } else {
            (
                self.weights(w, &[0, 3, 1, 2], "convolution")?,
                channels / b.max(1),
            )
        };
        let (sw, sh) = (o.i32(1, 1)?.max(1) as usize, o.i32(2, 1)?.max(1) as usize);
        let first = if depthwise { 5 } else { 4 };
        let (dw, dh) = (
            o.i32(first, 1)?.max(1) as usize,
            o.i32(first + 1, 1)?.max(1) as usize,
        );
        let pads = if o.i8(0)? != 0 {
            ("pads", Attr::Ints(vec![0; 4]))
        } else if let Ok((h, wide)) = self.side(t) {
            let (top, bottom) = same(h, kh, sh, dh);
            let (left, right) = same(wide, kw, sw, dw);
            ("pads", Attr::Ints(vec![top, left, bottom, right]))
        } else {
            // a size known only when it runs: ONNX has TensorFlow's rule by name
            ("auto_pad", Attr::Text("SAME_UPPER"))
        };
        let x = self.name(t)?;
        let x = self.channels_first(&x);
        let mut names = vec![x, weights];
        if let Some(bias) = at(2) {
            names.push(self.name(bias)?);
        }
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let y = self.g.op(
            "Conv",
            &names,
            &[
                ("kernel_shape", Attr::Ints(vec![kh as i64, kw as i64])),
                ("strides", Attr::Ints(vec![sh as i64, sw as i64])),
                ("dilations", Attr::Ints(vec![dh as i64, dw as i64])),
                pads,
                ("group", Attr::Int(groups.max(1) as i64)),
            ],
        );
        let y = self.channels_last(&y);
        self.done(out, y, o.i8(if depthwise { 4 } else { 3 })?)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "a convolution's settings, from two operators that store them differently"
    )]
    fn up_convolution(
        &mut self,
        t: usize,
        w: usize,
        bias: Option<usize>,
        stride: (i32, i32),
        padded: bool,
        out: usize,
        activation: i8,
    ) -> Result<()> {
        let own = self.tensor(w)?.shape.clone();
        let [_, kh, kw, _] = own[..] else {
            return Err(bad("a convolution's weights have no size"));
        };
        let (from, to) = (self.side(t)?, self.side(out)?);
        // what the full result has beyond the size wanted is cut, half before; what it lacks is added after
        let fit = |from: usize, to: usize, k: usize, s: i32| {
            let full = (from as i64 - 1) * i64::from(s) + k as i64;
            let over = full - to as i64;
            let cut = if padded { over.max(0) } else { 0 };
            (cut / 2, cut - cut / 2, (-over).max(0))
        };
        let (top, bottom, down) = fit(from.0, to.0, kh, stride.0);
        let (left, right, along) = fit(from.1, to.1, kw, stride.1);
        let weights = self.weights(w, &[3, 0, 1, 2], "up")?;
        let x = self.name(t)?;
        let x = self.channels_first(&x);
        let mut names = vec![x, weights];
        if let Some(b) = bias {
            names.push(self.name(b)?);
        }
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let y = self.g.op(
            "ConvTranspose",
            &names,
            &[
                ("kernel_shape", Attr::Ints(vec![kh as i64, kw as i64])),
                (
                    "strides",
                    Attr::Ints(vec![i64::from(stride.0), i64::from(stride.1)]),
                ),
                ("pads", Attr::Ints(vec![top, left, bottom, right])),
                ("output_padding", Attr::Ints(vec![down, along])),
            ],
        );
        let y = self.channels_last(&y);
        self.done(out, y, activation)
    }

    /// A matrix kept 4 or 8 bits wide, as ONNX Runtime's `MatMulNBits` takes it: a scale per run of [`BLOCK`]
    /// weights (here the row's own), each number moved up to start at 0.
    fn kept_matrix(&mut self, x: &str, w: usize) -> Result<Option<String>> {
        let Some(c) = self.constant(w)? else {
            return Ok(None);
        };
        let Values::Quantized { bits, n, q } = &c.values else {
            return Ok(None);
        };
        let [rows, wide] = c.shape[..] else {
            return Ok(None);
        };
        let per_row = q.axis == 0 && q.scale.len() == rows;
        if n.len() < KEEP_QUANTIZED
            || !matches!(bits, 4 | 8)
            || !(per_row || q.scale.len() == 1)
            || q.zero.iter().any(|z| *z != 0)
        {
            return Ok(None);
        }
        let bits = *bits;
        let runs = wide.div_ceil(BLOCK);
        let blob = BLOCK * usize::from(bits) / 8;
        let (mut raw, mut scales) = (
            Vec::with_capacity(rows * runs * blob),
            Vec::with_capacity(rows * runs),
        );
        for (r, row) in n.chunks(wide).enumerate() {
            let scale = if per_row { q.scale[r] } else { q.scale[0] };
            for run in row.chunks(BLOCK) {
                scales.push(scale);
                let at = |i: usize| run.get(i).copied().unwrap_or(0);
                if bits == 4 {
                    for i in (0..BLOCK).step_by(2) {
                        raw.push(((at(i) + 8) as u8) | (((at(i + 1) + 8) as u8) << 4));
                    }
                } else {
                    raw.extend((0..BLOCK).map(|i| (at(i) + 128) as u8));
                }
            }
        }
        let b = self.g.fresh();
        self.g.initializer(
            &b,
            onnx::UINT8,
            &[rows as i64, runs as i64, blob as i64],
            &raw,
        );
        let s = self.g.floats(&[(rows * runs) as i64], &scales);
        let y = self.g.fresh();
        self.g.node(
            "com.microsoft",
            "MatMulNBits",
            &[x, &b, &s],
            &[&y],
            &[
                ("K", Attr::Int(wide as i64)),
                ("N", Attr::Int(rows as i64)),
                ("bits", Attr::Int(i64::from(bits))),
                ("block_size", Attr::Int(BLOCK as i64)),
                ("accuracy_level", Attr::Int(4)),
            ],
        );
        Ok(Some(y))
    }

    fn dense(&mut self, op: &Op<'a>, t: usize, w: usize, bias: bool, out: usize) -> Result<()> {
        let o = op.options.ok_or_else(|| bad("a layer has no settings"))?;
        if o.i8(1)? != 0 {
            return Err(Error(
                "Fusion can't run this model: its weights are shuffled for another computer".into(),
            ));
        }
        let own = self.tensor(w)?.shape.clone();
        let [_, wide] = own[..] else {
            return Err(bad("a layer's weights have no size"));
        };
        let mut x = self.name(t)?;
        if !o.bool(2)? {
            let to = self.g.longs(&[-1, wide as i64]);
            x = self.g.op("Reshape", &[&x, &to], &[]);
        }
        let mut y = match self.kept_matrix(&x, w)? {
            Some(y) => y,
            None => {
                let weights = if self.constant(w)?.is_some() {
                    self.weights(w, &[1, 0], "dense")?
                } else {
                    let n = self.name(w)?;
                    self.g.op("Transpose", &[&n], &[perm(&[1, 0])])
                };
                self.g.op("MatMul", &[&x, &weights], &[])
            }
        };
        if bias {
            let b = usize::try_from(op.inputs[2]).map_err(|_| bad("a layer misses its bias"))?;
            let b = self.name(b)?;
            y = self.g.op("Add", &[&y, &b], &[]);
        }
        self.done(out, y, o.i8(0)?)
    }

    /// Rows of a table by number, a quantized table read as it is and worked out after.
    fn lookup(&mut self, ids: usize, table: usize, out: usize) -> Result<()> {
        let at = self.name(ids)?;
        let kept = match self.constant(table)? {
            Some(Const {
                shape,
                values: Values::Quantized { n, q, .. },
                ..
            }) if q.zero.iter().all(|z| *z == 0)
                && shape.len() == 2
                && (q.scale.len() == 1 || (q.axis == 0 && q.scale.len() == shape[0])) =>
            {
                let raw: Vec<u8> = n.iter().map(|v| *v as i8 as u8).collect();
                Some((shape.clone(), raw, q.scale.clone()))
            }
            _ => None,
        };
        let y = if let Some((shape, raw, scale)) = kept {
            let name = self.g.fresh();
            let dims = [shape[0] as i64, shape[1] as i64];
            self.g.initializer(&name, onnx::INT8, &dims, &raw);
            let rows = self.g.op("Gather", &[&name, &at], &[]);
            let rows = self.g.op(
                "Cast",
                &[&rows],
                &[("to", Attr::Int(i64::from(onnx::FLOAT)))],
            );
            let s = if scale.len() == 1 {
                self.g.floats(&[], &scale)
            } else {
                let s = self.g.floats(&[scale.len() as i64, 1], &scale);
                self.g.op("Gather", &[&s, &at], &[])
            };
            self.g.op("Mul", &[&rows, &s], &[])
        } else {
            let t = self.name(table)?;
            self.g.op("Gather", &[&t, &at], &[])
        };
        self.done(out, y, 0)
    }

    fn slice(&mut self, t: usize, begin: usize, size: usize, out: usize) -> Result<()> {
        let x = self.name(t)?;
        let rank = self.tensor(t)?.shape.len() as i64;
        let from = self.longs(begin)?;
        let known = (
            self.constant(begin)?.map(Const::ints).transpose()?,
            self.constant(size)?.map(Const::ints).transpose()?,
        );
        let to = if let (Some(b), Some(s)) = &known {
            let ends: Vec<i64> = b
                .iter()
                .zip(s)
                .map(|(b, s)| if *s < 0 { i64::MAX } else { b + s })
                .collect();
            self.g.longs(&ends)
        } else {
            let s = self.longs(size)?;
            let sum = self.g.op("Add", &[&from, &s], &[]);
            let (zero, all) = (self.g.longs(&[0]), self.g.longs(&[i64::MAX]));
            let open = self.g.op("Less", &[&s, &zero], &[]);
            self.g.op("Where", &[&open, &all, &sum], &[])
        };
        let axes: Vec<i64> = (0..rank).collect();
        let axes = self.g.longs(&axes);
        let y = self.g.op("Slice", &[&x, &from, &to, &axes], &[]);
        self.done(out, y, 0)
    }

    fn strided_slice(
        &mut self,
        op: &Op<'a>,
        t: usize,
        [begin, end, step]: [usize; 3],
        out: usize,
    ) -> Result<()> {
        let o = op.options.ok_or_else(|| bad("a slice has no settings"))?;
        let mask = |id: usize| -> Result<u32> { Ok(o.i32(id, 0)? as u32) };
        let (begins, ends, dots, added, dropped) =
            (mask(0)?, mask(1)?, mask(2)?, mask(3)?, mask(4)?);
        if dots != 0 || added != 0 {
            return Err(Error(
                "Fusion can't run this model: it slices in a way Fusion doesn't know".into(),
            ));
        }
        let steps = self.need(step, "slices")?.ints()?;
        let mut y = self.name(t)?;
        // dimensions taken whole or in part, then the ones a single place is picked from
        let part: Vec<usize> = (0..steps.len())
            .filter(|i| {
                dropped >> i & 1 == 0
                    && !(begins >> i & 1 == 1 && ends >> i & 1 == 1 && steps[*i] == 1)
            })
            .collect();
        if !part.is_empty() {
            let from = self.places(begin, &part, begins, &steps, false)?;
            let to = self.places(end, &part, ends, &steps, true)?;
            let axes: Vec<i64> = part.iter().map(|i| *i as i64).collect();
            let axes = self.g.longs(&axes);
            let by: Vec<i64> = part.iter().map(|i| steps[*i]).collect();
            let by = self.g.longs(&by);
            y = self.g.op("Slice", &[&y, &from, &to, &axes, &by], &[]);
        }
        for i in (0..steps.len()).rev().filter(|i| dropped >> i & 1 == 1) {
            let at = if let Some(c) = self.constant(begin)? {
                let v = c.ints()?[i];
                self.scalar(v)
            } else {
                let b = self.longs(begin)?;
                let i = self.scalar(i as i64);
                self.g.op("Gather", &[&b, &i], &[])
            };
            y = self
                .g
                .op("Gather", &[&y, &at], &[("axis", Attr::Int(i as i64))]);
        }
        self.done(out, y, 0)
    }

    /// A slice's starts or ends in the dimensions `part`, open where the mask says.
    fn places(
        &mut self,
        t: usize,
        part: &[usize],
        mask: u32,
        steps: &[i64],
        end: bool,
    ) -> Result<String> {
        let open = |i: usize| match (end, steps[i] > 0) {
            (false, true) => 0,
            (true, true) | (false, false) => i64::MAX,
            (true, false) => i64::MIN,
        };
        if let Some(c) = self.constant(t)? {
            let v = c.ints()?;
            let v: Vec<i64> = part
                .iter()
                .map(|&i| if mask >> i & 1 == 1 { open(i) } else { v[i] })
                .collect();
            return Ok(self.g.longs(&v));
        }
        let all = self.longs(t)?;
        let mut each = Vec::new();
        for &i in part {
            each.push(if mask >> i & 1 == 1 {
                self.g.longs(&[open(i)])
            } else {
                let i = self.g.longs(&[i as i64]);
                self.g.op("Gather", &[&all, &i], &[])
            });
        }
        let each: Vec<&str> = each.iter().map(String::as_str).collect();
        Ok(self.g.op("Concat", &each, &[("axis", Attr::Int(0))]))
    }

    /// `update` written over part of `t`, along the one dimension where they differ (a language model's memory).
    fn put_slice(&mut self, t: usize, update: usize, start: usize, out: usize) -> Result<()> {
        let (a, b) = (self.tensor(t)?, self.tensor(update)?);
        let differ: Vec<usize> = (0..a.shape.len())
            .filter(|&i| {
                a.free[i] || b.free.get(i) == Some(&true) || b.shape.get(i) != Some(&a.shape[i])
            })
            .collect();
        let [axis] = differ[..] else {
            return Err(Error(
                "Fusion can't run this model: it writes over a tensor in more than one direction"
                    .into(),
            ));
        };
        let axis = axis as i64;
        let (x, u) = (self.name(t)?, self.name(update)?);
        let start = self.longs(start)?;
        let i = self.g.longs(&[axis]);
        let from = self.g.op("Gather", &[&start, &i], &[]);
        let shape = self.g.op("Shape", &[&u], &[]);
        let len = self.g.op("Gather", &[&shape, &i], &[]);
        let to = self.g.op("Add", &[&from, &len], &[]);
        let (zero, all) = (self.g.longs(&[0]), self.g.longs(&[i64::MAX]));
        let before = self.g.op("Slice", &[&x, &zero, &from, &i], &[]);
        let after = self.g.op("Slice", &[&x, &to, &all, &i], &[]);
        let y = self.g.op(
            "Concat",
            &[&before, &u, &after],
            &[("axis", Attr::Int(axis))],
        );
        self.done(out, y, 0)
    }

    /// The spectrum of each row (`RFFT2D` one row high), as its real and imaginary halves.
    fn fourier(&mut self, t: usize, length: usize, out: usize) -> Result<()> {
        let n = self.need(length, "sizes")?.ints()?;
        let ([1, n], Some(row)) = (&n[..], self.tensor(t)?.shape.last().copied()) else {
            return Err(Error(
                "Fusion can't run this model: it takes a two-dimensional spectrum".into(),
            ));
        };
        let n = usize::try_from(*n).map_err(|_| bad("a spectrum has no size"))?;
        let bins = n / 2 + 1;
        let x = self.name(t)?;
        for (form, imaginary) in [("real", false), ("imaginary", true)] {
            // (rows shorter than the spectrum are taken as ending in zeros, longer ones are cut)
            let mut m = vec![0.0f32; row * bins];
            for i in 0..row.min(n) {
                for k in 0..bins {
                    let a = -2.0 * std::f64::consts::PI * ((i * k) % n) as f64 / n as f64;
                    m[i * bins + k] = if imaginary { a.sin() } else { a.cos() } as f32;
                }
            }
            let m = self.g.floats(&[row as i64, bins as i64], &m);
            let y = self.g.op("MatMul", &[&x, &m], &[]);
            self.stored.insert((out, form), y);
        }
        Ok(())
    }
}

/// A pooling's settings.
fn pool(
    [kh, kw]: [usize; 2],
    [sh, sw]: [usize; 2],
    padded: bool,
    size: Option<(usize, usize)>,
) -> Vec<(&'static str, Attr)> {
    let pads = match (padded, size) {
        (false, _) => ("pads", Attr::Ints(vec![0; 4])),
        (true, None) => ("auto_pad", Attr::Text("SAME_UPPER")),
        (true, Some((h, w))) => {
            let ((top, bottom), (left, right)) = (same(h, kh, sh, 1), same(w, kw, sw, 1));
            ("pads", Attr::Ints(vec![top, left, bottom, right]))
        }
    };
    vec![
        ("kernel_shape", Attr::Ints(vec![kh as i64, kw as i64])),
        ("strides", Attr::Ints(vec![sh as i64, sw as i64])),
        pads,
    ]
}

/// ONNX's element type for TensorFlow Lite's.
fn element(kind: i8) -> Result<i32> {
    Ok(match kind {
        consts::F32 | consts::F16 => onnx::FLOAT,
        consts::I32 => onnx::INT32,
        consts::U8 => onnx::UINT8,
        consts::I64 => onnx::INT64,
        consts::BOOL => onnx::BOOL,
        consts::I8 => onnx::INT8,
        n => {
            return Err(Error(format!(
                "Fusion can't run this model: it computes on numbers of a type ({n}) Fusion doesn't know"
            )));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_padding_is_tensorflows_more_after_than_before() {
        assert_eq!(same(224, 3, 2, 1), (0, 1));
        assert_eq!(same(225, 3, 2, 1), (1, 1));
        assert_eq!(same(10, 3, 1, 2), (2, 2));
        assert_eq!(same(8, 2, 2, 1), (0, 0));
    }

    #[test]
    fn a_file_that_is_no_model_is_refused_and_a_cut_one_is_no_crash() {
        assert!(to_onnx(b"not a model at all", 0).is_err());
        let mut cut = vec![0xff; 64];
        cut[4..8].copy_from_slice(b"TFL3");
        assert!(to_onnx(&cut, 0).is_err());
        cut[..4].copy_from_slice(&16u32.to_le_bytes());
        assert!(signatures(&cut).is_err());
        assert_eq!(plain("serving_default_images:0"), "images");
    }
}
