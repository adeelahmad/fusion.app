//! An ONNX model written out (`ModelProto`, protobuf by hand: the few messages a graph needs).

/// ONNX's element types.
pub const FLOAT: i32 = 1;
pub const UINT8: i32 = 2;
pub const INT8: i32 = 3;
pub const INT32: i32 = 6;
pub const INT64: i32 = 7;
pub const BOOL: i32 = 9;

/// A protobuf message being written.
#[derive(Default)]
struct Msg(Vec<u8>);

impl Msg {
    fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
    }

    fn int(&mut self, field: u32, v: i64) {
        self.varint(u64::from(field << 3));
        self.varint(v as u64);
    }

    fn float(&mut self, field: u32, v: f32) {
        self.varint(u64::from(field << 3 | 5));
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn data(&mut self, field: u32, v: &[u8]) {
        self.varint(u64::from(field << 3 | 2));
        self.varint(v.len() as u64);
        self.0.extend_from_slice(v);
    }

    fn msg(&mut self, field: u32, m: &Msg) {
        self.data(field, &m.0);
    }
}

/// A node's attribute.
#[derive(Debug, Clone)]
pub enum Attr {
    Int(i64),
    Float(f32),
    Ints(Vec<i64>),
    Text(&'static str),
}

/// A dimension: fixed, or free and named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dim {
    Fixed(i64),
    Free(String),
}

/// The graph being built.
#[derive(Default)]
pub struct Graph {
    nodes: Vec<Msg>,
    initializers: Vec<Msg>,
    inputs: Vec<Msg>,
    outputs: Vec<Msg>,
    weights: Vec<u8>,
    next: usize,
}

/// A model written out: the graph, and its larger tensors beside it, each once. Inside the graph they would be copied
/// with every message that holds them, and again by whoever reads it: a model of 1 GB took five to load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Onnx {
    /// The `ModelProto`, which says where in [`Onnx::weights`] each large tensor is.
    pub graph: Vec<u8>,
    /// What the graph calls the file [`WEIGHTS`].
    pub weights: Vec<u8>,
}

/// The name the graph gives the file its larger tensors are in.
pub const WEIGHTS: &str = "weights";
/// Tensors under this many bytes stay in the graph (shapes and the like, which whoever loads it wants at hand).
const LARGE: usize = 4096;
/// Where a tensor beside the graph may start (a page: what loads it may map it).
const PAGE: usize = 4096;

fn value_info(name: &str, kind: i32, dims: &[Dim]) -> Msg {
    let mut shape = Msg::default();
    for d in dims {
        let mut dim = Msg::default();
        match d {
            Dim::Fixed(n) => dim.int(1, *n),
            Dim::Free(name) => dim.data(2, name.as_bytes()),
        }
        shape.msg(1, &dim);
    }
    let mut tensor = Msg::default();
    tensor.int(1, i64::from(kind));
    tensor.msg(2, &shape);
    let mut ty = Msg::default();
    ty.msg(1, &tensor);
    let mut out = Msg::default();
    out.data(1, name.as_bytes());
    out.msg(2, &ty);
    out
}

impl Graph {
    /// A name nothing else has.
    pub fn fresh(&mut self) -> String {
        self.next += 1;
        format!("_{}", self.next)
    }

    pub fn input(&mut self, name: &str, kind: i32, dims: &[Dim]) {
        self.inputs.push(value_info(name, kind, dims));
    }

    pub fn output(&mut self, name: &str, kind: i32, dims: &[Dim]) {
        self.outputs.push(value_info(name, kind, dims));
    }

    /// Stores a tensor's bytes (little-endian) under `name`.
    pub fn initializer(&mut self, name: &str, kind: i32, dims: &[i64], raw: &[u8]) {
        let mut t = Msg::default();
        for d in dims {
            t.int(1, *d);
        }
        t.int(2, i64::from(kind));
        t.data(8, name.as_bytes());
        if raw.len() < LARGE {
            t.data(9, raw);
        } else {
            let at = self.weights.len().next_multiple_of(PAGE);
            self.weights.resize(at, 0);
            self.weights.extend_from_slice(raw);
            for (key, value) in [
                ("location", WEIGHTS.to_string()),
                ("offset", at.to_string()),
                ("length", raw.len().to_string()),
            ] {
                let mut e = Msg::default();
                e.data(1, key.as_bytes());
                e.data(2, value.as_bytes());
                t.msg(13, &e);
            }
            t.int(14, 1);
        }
        self.initializers.push(t);
    }

    pub fn floats(&mut self, dims: &[i64], v: &[f32]) -> String {
        let name = self.fresh();
        let raw: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        self.initializer(&name, FLOAT, dims, &raw);
        name
    }

    pub fn longs(&mut self, v: &[i64]) -> String {
        let name = self.fresh();
        let raw: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        self.initializer(&name, INT64, &[v.len() as i64], &raw);
        name
    }

    /// Adds a node with the outputs named. An empty input name leaves an optional input out.
    pub fn node(
        &mut self,
        domain: &str,
        op: &str,
        inputs: &[&str],
        outputs: &[&str],
        attrs: &[(&str, Attr)],
    ) {
        let mut n = Msg::default();
        for i in inputs {
            n.data(1, i.as_bytes());
        }
        for o in outputs {
            n.data(2, o.as_bytes());
        }
        n.data(4, op.as_bytes());
        for (name, a) in attrs {
            let mut m = Msg::default();
            m.data(1, name.as_bytes());
            match a {
                Attr::Int(v) => {
                    m.int(3, *v);
                    m.int(20, 2);
                }
                Attr::Float(v) => {
                    m.float(2, *v);
                    m.int(20, 1);
                }
                Attr::Ints(v) => {
                    for x in v {
                        m.int(8, *x);
                    }
                    m.int(20, 7);
                }
                Attr::Text(v) => {
                    m.data(4, v.as_bytes());
                    m.int(20, 3);
                }
            }
            n.msg(5, &m);
        }
        if !domain.is_empty() {
            n.data(7, domain.as_bytes());
        }
        self.nodes.push(n);
    }

    /// A node with one output, which it names.
    pub fn op(&mut self, op: &str, inputs: &[&str], attrs: &[(&str, Attr)]) -> String {
        let out = self.fresh();
        self.node("", op, inputs, &[&out], attrs);
        out
    }

    /// The model, written out.
    pub fn finish(self) -> Onnx {
        let mut g = Msg::default();
        for n in &self.nodes {
            g.msg(1, n);
        }
        g.data(2, b"litert");
        for i in &self.initializers {
            g.msg(5, i);
        }
        for i in &self.inputs {
            g.msg(11, i);
        }
        for o in &self.outputs {
            g.msg(12, o);
        }
        let mut m = Msg::default();
        m.int(1, 9);
        m.data(2, b"fusion-litert");
        m.msg(7, &g);
        for (domain, version) in [("", 20), ("com.microsoft", 1)] {
            let mut o = Msg::default();
            o.data(1, domain.as_bytes());
            o.int(2, version);
            m.msg(8, &o);
        }
        Onnx {
            graph: m.0,
            weights: self.weights,
        }
    }
}
