//! Just enough of FlatBuffers to read a `.tflite` file: tables, vectors and strings, every read checked against the
//! file's length, so a damaged file is an error and never a crash.

use crate::{Error, Result};

fn short() -> Error {
    Error("the model file is damaged: it points outside itself".into())
}

fn bytes<const N: usize>(b: &[u8], at: usize) -> Result<[u8; N]> {
    let end = at.checked_add(N).ok_or_else(short)?;
    b.get(at..end)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(short)
}

fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(bytes(b, at)?))
}

/// A table in the file.
#[derive(Clone, Copy)]
pub struct Table<'a> {
    b: &'a [u8],
    at: usize,
}

/// A vector in the file: where its first element is, and how many it has.
#[derive(Clone, Copy)]
pub struct Vector<'a> {
    b: &'a [u8],
    at: usize,
    pub len: usize,
}

impl<'a> Table<'a> {
    /// The file's root table.
    pub fn root(b: &'a [u8]) -> Result<Table<'a>> {
        let at = u32_at(b, 0)? as usize;
        u32_at(b, at)?;
        Ok(Table { b, at })
    }

    /// Where field `id` is, or None when the file leaves it out (its default holds).
    fn field(&self, id: usize) -> Result<Option<usize>> {
        let back = i32::from_le_bytes(bytes(self.b, self.at)?);
        let vt = (self.at as i64) - i64::from(back);
        let vt = usize::try_from(vt).map_err(|_| short())?;
        let size = usize::from(u16::from_le_bytes(bytes(self.b, vt)?));
        let slot = 4 + 2 * id;
        if slot + 2 > size {
            return Ok(None);
        }
        let off = usize::from(u16::from_le_bytes(bytes(self.b, vt + slot)?));
        Ok((off != 0).then_some(self.at + off))
    }

    pub fn i32(&self, id: usize, default: i32) -> Result<i32> {
        match self.field(id)? {
            Some(at) => Ok(i32::from_le_bytes(bytes(self.b, at)?)),
            None => Ok(default),
        }
    }

    pub fn u32(&self, id: usize, default: u32) -> Result<u32> {
        match self.field(id)? {
            Some(at) => u32_at(self.b, at),
            None => Ok(default),
        }
    }

    pub fn u64(&self, id: usize) -> Result<u64> {
        match self.field(id)? {
            Some(at) => Ok(u64::from_le_bytes(bytes(self.b, at)?)),
            None => Ok(0),
        }
    }

    pub fn f32(&self, id: usize, default: f32) -> Result<f32> {
        match self.field(id)? {
            Some(at) => Ok(f32::from_le_bytes(bytes(self.b, at)?)),
            None => Ok(default),
        }
    }

    pub fn i8(&self, id: usize) -> Result<i8> {
        match self.field(id)? {
            Some(at) => Ok(i8::from_le_bytes(bytes(self.b, at)?)),
            None => Ok(0),
        }
    }

    pub fn bool(&self, id: usize) -> Result<bool> {
        Ok(self.i8(id)? != 0)
    }

    pub fn table(&self, id: usize) -> Result<Option<Table<'a>>> {
        let Some(at) = self.field(id)? else {
            return Ok(None);
        };
        let to = at + u32_at(self.b, at)? as usize;
        u32_at(self.b, to)?;
        Ok(Some(Table { b: self.b, at: to }))
    }

    /// A vector field; one the file leaves out is empty.
    pub fn vector(&self, id: usize) -> Result<Vector<'a>> {
        let Some(at) = self.field(id)? else {
            return Ok(Vector {
                b: self.b,
                at: 0,
                len: 0,
            });
        };
        let to = at + u32_at(self.b, at)? as usize;
        Ok(Vector {
            b: self.b,
            at: to + 4,
            len: u32_at(self.b, to)? as usize,
        })
    }

    pub fn text(&self, id: usize) -> Result<String> {
        Ok(String::from_utf8_lossy(self.vector(id)?.bytes()?).into_owned())
    }

    pub fn ints(&self, id: usize) -> Result<Vec<i32>> {
        self.vector(id)?.ints()
    }
}

impl<'a> Vector<'a> {
    fn slice(&self, width: usize) -> Result<&'a [u8]> {
        let n = self.len.checked_mul(width).ok_or_else(short)?;
        let end = self.at.checked_add(n).ok_or_else(short)?;
        self.b.get(self.at..end).ok_or_else(short)
    }

    pub fn bytes(&self) -> Result<&'a [u8]> {
        self.slice(1)
    }

    pub fn u16s(&self) -> Result<Vec<u16>> {
        let (n, _) = self.slice(2)?.as_chunks::<2>();
        Ok(n.iter().map(|c| u16::from_le_bytes(*c)).collect())
    }

    pub fn ints(&self) -> Result<Vec<i32>> {
        let (n, _) = self.slice(4)?.as_chunks::<4>();
        Ok(n.iter().map(|c| i32::from_le_bytes(*c)).collect())
    }

    pub fn floats(&self) -> Result<Vec<f32>> {
        let (n, _) = self.slice(4)?.as_chunks::<4>();
        Ok(n.iter().map(|c| f32::from_le_bytes(*c)).collect())
    }

    pub fn longs(&self) -> Result<Vec<i64>> {
        let (n, _) = self.slice(8)?.as_chunks::<8>();
        Ok(n.iter().map(|c| i64::from_le_bytes(*c)).collect())
    }

    /// The tables this vector points to.
    pub fn tables(&self) -> Result<Vec<Table<'a>>> {
        self.slice(4)?;
        (0..self.len)
            .map(|i| {
                let at = self.at + 4 * i;
                let to = at + u32_at(self.b, at)? as usize;
                u32_at(self.b, to)?;
                Ok(Table { b: self.b, at: to })
            })
            .collect()
    }
}
