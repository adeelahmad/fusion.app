//! A model's stored tensors: read from the file's buffers, half floats widened, quantized weights kept as they are
//! until something needs them as floats, sparse weights filled in.

use crate::flat::{Table, Vector};
use crate::{Error, Result};

/// TensorFlow Lite's element types used here.
pub const F32: i8 = 0;
pub const F16: i8 = 1;
pub const I32: i8 = 2;
pub const U8: i8 = 3;
pub const I64: i8 = 4;
pub const BOOL: i8 = 6;
pub const I16: i8 = 7;
pub const I8: i8 = 9;
pub const I4: i8 = 17;

/// How a tensor's whole numbers stand for real ones: `scale × (n − zero)`, one for all or one per slice of `axis`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Quant {
    pub scale: Vec<f32>,
    pub zero: Vec<i64>,
    pub axis: usize,
}

/// A stored tensor's values.
#[derive(Debug, Clone, PartialEq)]
pub enum Values {
    Floats(Vec<f32>),
    Ints(Vec<i64>),
    Bools(Vec<u8>),
    /// Quantized: `bits` wide (4 or 8, 16 and 32 for biases), one number each.
    Quantized {
        bits: u8,
        n: Vec<i32>,
        q: Quant,
    },
}

/// A stored tensor.
#[derive(Debug, Clone, PartialEq)]
pub struct Const {
    pub shape: Vec<usize>,
    pub kind: i8,
    pub values: Values,
}

/// A half float widened.
pub fn half(h: u16) -> f32 {
    let sign = if h & 0x8000 == 0 { 1.0f32 } else { -1.0 };
    let exp = i32::from((h >> 10) & 0x1f);
    let frac = f32::from(h & 0x3ff);
    sign * match exp {
        0 => frac * 2f32.powi(-24),
        31 if frac == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + frac / 1024.0) * 2f32.powi(exp - 15),
    }
}

/// How many elements a shape holds.
pub fn count(shape: &[usize]) -> usize {
    shape.iter().product()
}

fn numbers(kind: i8, raw: &[u8], n: usize) -> Option<Vec<i32>> {
    Some(match kind {
        U8 => raw.iter().map(|v| i32::from(*v)).collect(),
        I8 => raw.iter().map(|v| i32::from(*v as i8)).collect(),
        // two to a byte, the low half first
        I4 => raw
            .iter()
            .flat_map(|b| {
                let b = *b as i8;
                [i32::from((b << 4) >> 4), i32::from(b >> 4)]
            })
            .take(n)
            .collect(),
        I16 => raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i32::from(i16::from_le_bytes(*c)))
            .collect(),
        I32 => raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| i32::from_le_bytes(*c))
            .collect(),
        _ => return None,
    })
}

impl Const {
    /// The tensor the bytes hold.
    pub fn read(kind: i8, shape: Vec<usize>, raw: &[u8], q: Quant) -> Result<Const> {
        let n = count(&shape);
        let values = match kind {
            F32 => Values::Floats(
                raw.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f32::from_le_bytes(*c))
                    .collect(),
            ),
            F16 => Values::Floats(
                raw.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| half(u16::from_le_bytes(*c)))
                    .collect(),
            ),
            BOOL => Values::Bools(raw.to_vec()),
            I64 => Values::Ints(
                raw.as_chunks::<8>()
                    .0
                    .iter()
                    .map(|c| i64::from_le_bytes(*c))
                    .collect(),
            ),
            _ => {
                let v = numbers(kind, raw, n).ok_or_else(|| {
                    Error(format!(
                        "the model stores numbers of a type ({kind}) Fusion can't read"
                    ))
                })?;
                if q.scale.is_empty() {
                    Values::Ints(v.into_iter().map(i64::from).collect())
                } else {
                    let bits = match kind {
                        I4 => 4,
                        I16 => 16,
                        I32 => 32,
                        _ => 8,
                    };
                    Values::Quantized { bits, n: v, q }
                }
            }
        };
        let c = Const {
            shape,
            kind,
            values,
        };
        if c.len() != n {
            return Err(Error(format!(
                "the model file is damaged: a tensor of {n} numbers holds {}",
                c.len()
            )));
        }
        Ok(c)
    }

    pub fn len(&self) -> usize {
        match &self.values {
            Values::Floats(v) => v.len(),
            Values::Ints(v) => v.len(),
            Values::Bools(v) => v.len(),
            Values::Quantized { n, .. } => n.len(),
        }
    }

    /// The values as floats (quantized ones worked out).
    pub fn floats(&self) -> Result<Vec<f32>> {
        match &self.values {
            Values::Floats(v) => Ok(v.clone()),
            Values::Ints(v) => Ok(v.iter().map(|x| *x as f32).collect()),
            Values::Bools(_) => Err(Error("a yes/no tensor was used as numbers".into())),
            Values::Quantized { n, q, .. } => {
                let zero = |i: usize| q.zero.get(i).or(q.zero.first()).copied().unwrap_or(0);
                if q.scale.len() == 1 {
                    let (s, z) = (q.scale[0], zero(0));
                    return Ok(n.iter().map(|v| s * (i64::from(*v) - z) as f32).collect());
                }
                let slices = self.shape.get(q.axis).copied().unwrap_or(0);
                if slices != q.scale.len() {
                    return Err(Error(format!(
                        "the model file is damaged: {} scales for {slices} slices",
                        q.scale.len()
                    )));
                }
                let inner = count(&self.shape[q.axis + 1..]).max(1);
                Ok(n.iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let c = (i / inner) % slices;
                        q.scale[c] * (i64::from(*v) - zero(c)) as f32
                    })
                    .collect())
            }
        }
    }

    /// The values as whole numbers (shapes, axes, positions).
    pub fn ints(&self) -> Result<Vec<i64>> {
        match &self.values {
            Values::Ints(v) => Ok(v.clone()),
            Values::Quantized { n, .. } => Ok(n.iter().map(|v| i64::from(*v)).collect()),
            _ => Err(Error("a tensor of positions holds fractions".into())),
        }
    }
}

/// One dimension of a sparse tensor.
enum Level {
    Dense(usize),
    Sparse {
        segments: Vec<usize>,
        indices: Vec<usize>,
    },
}

fn index_vector(t: Option<Table<'_>>, kind: i8) -> Result<Vec<usize>> {
    let Some(t) = t else {
        return Ok(Vec::new());
    };
    let v: Vector<'_> = t.vector(0)?;
    Ok(match kind {
        1 => v.ints()?.into_iter().map(|x| x.max(0) as usize).collect(),
        2 => v.u16s()?.into_iter().map(usize::from).collect(),
        3 => v.bytes()?.iter().map(|x| usize::from(*x)).collect(),
        _ => Vec::new(),
    })
}

/// A sparse tensor's layout: the order its dimensions (and block dimensions) are walked in, and each one's entries.
pub struct Sparsity {
    order: Vec<usize>,
    blocks: Vec<usize>,
    levels: Vec<Level>,
}

impl Sparsity {
    pub fn read(t: Table<'_>) -> Result<Sparsity> {
        let us = |v: Vec<i32>| v.into_iter().map(|x| x.max(0) as usize).collect();
        let mut levels = Vec::new();
        for d in t.vector(2)?.tables()? {
            levels.push(if d.i8(0)? == 0 {
                Level::Dense(d.i32(1, 0)?.max(0) as usize)
            } else {
                Level::Sparse {
                    segments: index_vector(d.table(3)?, d.i8(2)?)?,
                    indices: index_vector(d.table(5)?, d.i8(4)?)?,
                }
            });
        }
        Ok(Sparsity {
            order: us(t.ints(0)?),
            blocks: us(t.ints(1)?),
            levels,
        })
    }

    /// The tensor with its zeros filled in: `given`'s values, in the file's order, each put where it belongs.
    pub fn fill(&self, shape: &[usize], given: &[f32]) -> Result<Vec<f32>> {
        let bad = || Error("the model file is damaged: its sparse weights don't add up".into());
        let rank = shape.len();
        if self.levels.len() != self.order.len() || rank + self.blocks.len() != self.order.len() {
            return Err(bad());
        }
        // a block dimension's size is its level's (always dense)
        let mut block = vec![1usize; rank];
        for (k, &d) in self.blocks.iter().enumerate() {
            let level = self
                .order
                .iter()
                .position(|&o| o == rank + k)
                .ok_or_else(bad)?;
            let Level::Dense(n) = &self.levels[level] else {
                return Err(bad());
            };
            *block.get_mut(d).ok_or_else(bad)? = *n;
        }
        // every stored value's position, level by level: (the node's number at this level, its coordinates)
        let mut at: Vec<(usize, Vec<usize>)> = vec![(0, vec![0; self.order.len()])];
        for (l, level) in self.levels.iter().enumerate() {
            let mut next = Vec::new();
            for (parent, coords) in at {
                match level {
                    Level::Dense(n) => {
                        for i in 0..*n {
                            let mut c = coords.clone();
                            c[l] = i;
                            next.push((parent * n + i, c));
                        }
                    }
                    Level::Sparse { segments, indices } => {
                        let from = *segments.get(parent).ok_or_else(bad)?;
                        let to = *segments.get(parent + 1).ok_or_else(bad)?;
                        for i in from..to {
                            let mut c = coords.clone();
                            c[l] = *indices.get(i).ok_or_else(bad)?;
                            next.push((i, c));
                        }
                    }
                }
            }
            at = next;
        }
        let mut out = vec![0.0; count(shape)];
        for (n, coords) in at {
            let mut pos = vec![0usize; rank];
            for (l, &d) in self.order.iter().enumerate() {
                if d < rank {
                    pos[d] += coords[l] * block[d];
                } else {
                    let to = *self.blocks.get(d - rank).ok_or_else(bad)?;
                    pos[to] += coords[l];
                }
            }
            let flat = pos.iter().zip(shape).fold(0, |a, (p, s)| a * s + p);
            *out.get_mut(flat).ok_or_else(bad)? = *given.get(n).ok_or_else(bad)?;
        }
        Ok(out)
    }
}

/// `v` (of `shape`) with its dimensions in the order `perm`, and the new shape.
pub fn transpose(v: &[f32], shape: &[usize], perm: &[usize]) -> (Vec<f32>, Vec<usize>) {
    let to: Vec<usize> = perm.iter().map(|&p| shape[p]).collect();
    let mut strides = vec![1usize; shape.len()];
    for i in (0..shape.len().saturating_sub(1)).rev() {
        strides[i] = strides[i + 1] * shape[i + 1];
    }
    let steps: Vec<usize> = perm.iter().map(|&p| strides[p]).collect();
    let mut out = Vec::with_capacity(v.len());
    let mut idx = vec![0usize; to.len()];
    let mut at = 0usize;
    for _ in 0..v.len() {
        out.push(v[at]);
        for d in (0..to.len()).rev() {
            idx[d] += 1;
            at += steps[d];
            if idx[d] < to[d] {
                break;
            }
            at -= steps[d] * to[d];
            idx[d] = 0;
        }
    }
    (out, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats_widen() {
        assert_eq!(half(0x3c00), 1.0);
        assert_eq!(half(0xc000), -2.0);
        assert_eq!(half(0x3555), 0.333_251_95);
        assert_eq!(half(0x0001), 2f32.powi(-24));
        assert_eq!(half(0), 0.0);
    }

    #[test]
    fn quantized_numbers_are_worked_out_per_slice_and_four_bits_unpacked() {
        let q = Quant {
            scale: vec![0.5, 2.0],
            zero: vec![0, 0],
            axis: 0,
        };
        // low half first: 1, -1 | 7, -8
        let c = Const::read(I4, vec![2, 2], &[0xf1, 0x87], q).unwrap();
        assert_eq!(c.floats().unwrap(), vec![0.5, -0.5, 14.0, -16.0]);
        let q = Quant {
            scale: vec![0.1],
            zero: vec![10],
            axis: 0,
        };
        let c = Const::read(I8, vec![1], &[20], q).unwrap();
        assert!((c.floats().unwrap()[0] - 1.0).abs() < 1e-6);
        assert!(Const::read(F32, vec![2], &[0; 4], Quant::default()).is_err());
    }

    #[test]
    fn a_transpose_moves_every_number() {
        let v: Vec<f32> = (0..24u8).map(f32::from).collect();
        let (t, s) = transpose(&v, &[2, 3, 4], &[2, 0, 1]);
        assert_eq!(s, vec![4, 2, 3]);
        assert_eq!(t[..6], [0.0, 4.0, 8.0, 12.0, 16.0, 20.0]);
    }

    #[test]
    fn sparse_blocks_go_where_they_belong() {
        // 4 × 2 in blocks of 2 along the first dimension, the second block row kept only: rows 2 and 3
        let s = Sparsity {
            order: vec![0, 1, 2],
            blocks: vec![0],
            levels: vec![
                Level::Dense(2),
                Level::Sparse {
                    segments: vec![0, 0, 1],
                    indices: vec![1],
                },
                Level::Dense(2),
            ],
        };
        let out = s.fill(&[4, 2], &[5.0, 6.0]).unwrap();
        assert_eq!(out, vec![0.0, 0.0, 0.0, 0.0, 0.0, 5.0, 0.0, 6.0]);
        assert!(s.fill(&[4, 2], &[5.0]).is_err());
    }
}
