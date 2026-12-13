//! Voiceprints as the catalogue keeps them, float16 blobs (numpy's rounding), and the vector sums
//! store.py does with numpy, each in the precision numpy does it in: a print read back is float32,
//! weights and means are float64.

use fusion_config::{PyError, Result};
use pycompat::Py;

/// numpy's float64 -> float16 (`npy_doublebits_to_halfbits`): the nearest, ties to even.
pub fn f16_bits(x: f64) -> u16 {
    let d = x.to_bits();
    let sign = ((d & 0x8000_0000_0000_0000) >> 48) as u16;
    let exp = d & 0x7ff0_0000_0000_0000;
    if exp >= 0x40f0_0000_0000_0000 {
        if exp == 0x7ff0_0000_0000_0000 {
            let sig = d & 0x000f_ffff_ffff_ffff;
            if sig != 0 {
                let mut h = 0x7c00u16 + (sig >> 42) as u16;
                if h == 0x7c00 {
                    h += 1;
                }
                return sign + h;
            }
        }
        return sign + 0x7c00;
    }
    if exp <= 0x3f00_0000_0000_0000 {
        if exp < 0x3e60_0000_0000_0000 {
            return sign;
        }
        let e = exp >> 52;
        let mut sig = 0x0010_0000_0000_0000 + (d & 0x000f_ffff_ffff_ffff);
        sig <<= e - 998;
        if (sig & 0x003f_ffff_ffff_ffff) != 0x0010_0000_0000_0000 {
            sig += 0x0010_0000_0000_0000;
        }
        return sign + (sig >> 53) as u16;
    }
    let h_exp = ((exp - 0x3f00_0000_0000_0000) >> 42) as u16;
    let mut sig = d & 0x000f_ffff_ffff_ffff;
    if (sig & 0x0000_07ff_ffff_ffff) != 0x0000_0200_0000_0000 {
        sig += 0x0000_0200_0000_0000;
    }
    let h_sig = (sig >> 42) as u16;
    sign + h_exp + h_sig
}

/// float16 -> float32, exactly (`npy_halfbits_to_floatbits`).
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = u32::from(h & 0x8000) << 16;
    let exp = u32::from((h >> 10) & 0x1f);
    let man = u32::from(h & 0x3ff);
    let bits = match exp {
        0 if man == 0 => sign,
        0 => {
            let mut e = 113u32;
            let mut m = man;
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            sign | (e << 23) | ((m & 0x3ff) << 13)
        }
        0x1f => sign | 0x7f80_0000 | (man << 13),
        _ => sign | ((exp + 112) << 23) | (man << 13),
    };
    f32::from_bits(bits)
}

/// `_blob(vec)`: `np.asarray(vec, dtype=np.float16).tobytes()` of numbers.
pub fn blob(v: &[f64]) -> Vec<u8> {
    v.iter().flat_map(|x| f16_bits(*x).to_le_bytes()).collect()
}

/// A Python number as numpy takes it into a float array (an int too big for a float is inf).
pub fn number(v: &Py) -> Result<f64> {
    match v {
        Py::Bool(b) => Ok(f64::from(u8::from(*b))),
        Py::Int(i) => Ok(num_traits::ToPrimitive::to_f64(i).unwrap_or(f64::INFINITY)),
        Py::Float(f) => Ok(*f),
        other => Err(PyError::new(
            "TypeError",
            format!(
                "float() argument must be a string or a real number, not '{}'",
                other.type_name()
            ),
        )),
    }
}

/// `_blob(v)` of a Python list of numbers.
pub fn blob_of(v: &Py) -> Result<Vec<u8>> {
    match v {
        Py::List(items) | Py::Tuple(items) => {
            let xs: Result<Vec<f64>> = items.iter().map(number).collect();
            Ok(blob(&xs?))
        }
        other => number(other).map(|x| blob(&[x])),
    }
}

/// `_vec(blob)`: `np.frombuffer(blob, dtype=np.float16).astype(np.float32)`.
pub fn vec(b: &Py) -> Result<Vec<f32>> {
    let Py::Bytes(bytes) = b else {
        return Err(PyError::new(
            "TypeError",
            format!("a bytes-like object is required, not '{}'", b.type_name()),
        ));
    };
    if bytes.len() % 2 != 0 {
        return Err(PyError::new(
            "ValueError",
            "buffer size must be a multiple of element size",
        ));
    }
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| f16_to_f32(u16::from_le_bytes(*c)))
        .collect())
}

/// `a @ b` of two float32 vectors (float32 sums).
pub fn dot32(a: &[f32], b: &[f32]) -> Result<f32> {
    same(a.len(), b.len())?;
    Ok(a.iter().zip(b).map(|(x, y)| x * y).sum())
}

/// `a @ b` of a float64 and a float32 vector (numpy makes both float64).
pub fn dot64(a: &[f64], b: &[f32]) -> Result<f64> {
    same(a.len(), b.len())?;
    Ok(a.iter().zip(b).map(|(x, y)| x * f64::from(*y)).sum())
}

fn same(a: usize, b: usize) -> Result<()> {
    if a == b {
        Ok(())
    } else {
        Err(PyError::new(
            "ValueError",
            format!(
                "matmul: Input operand 1 has a mismatch in its core dimension 0, with gufunc \
                 signature (n?,k),(k,m?)->(n?,m?) (size {b} is different from {a})"
            ),
        ))
    }
}

/// `v / max(float(np.linalg.norm(v)), 1e-9)` of a float32 vector: float32 again.
pub fn unit32(v: &[f32]) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    let d = (f64::from(norm)).max(1e-9) as f32;
    v.iter().map(|x| x / d).collect()
}

/// `v / max(float(np.linalg.norm(v)), 1e-9)` of a float64 vector.
pub fn unit64(v: &[f64]) -> Vec<f64> {
    let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    let d = norm.max(1e-9);
    v.iter().map(|x| x / d).collect()
}

/// `(np.stack(rows) * w[:, None]).sum(axis=0)`: float32 rows weighted in float64, summed in order.
pub fn weighted_sum(rows: &[&[f32]], weights: &[f64]) -> Result<Vec<f64>> {
    let Some(first) = rows.first() else {
        return Err(PyError::new(
            "ValueError",
            "need at least one array to stack",
        ));
    };
    let n = first.len();
    if rows.iter().any(|r| r.len() != n) {
        return Err(PyError::new(
            "ValueError",
            "all input arrays must have the same shape",
        ));
    }
    let mut out = vec![0.0f64; n];
    for (k, (r, w)) in rows.iter().zip(weights).enumerate() {
        for (o, x) in out.iter_mut().zip(r.iter()) {
            let term = f64::from(*x) * w;
            *o = if k == 0 { term } else { *o + term };
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_as_numpy_rounds_them() {
        let got: Vec<u16> = [
            0.1, -2.5, 65504.0, 70000.0, 1e-8, 0.0, -0.0, 0.33333, 65520.0, 65519.99, 3e-8,
        ]
        .iter()
        .map(|x| f16_bits(*x))
        .collect();
        assert_eq!(
            got,
            vec![
                0x2e66, 0xc100, 0x7bff, 0x7c00, 0, 0, 0x8000, 0x3555, 0x7c00, 0x7bff, 1
            ]
        );
        assert_eq!(f16_bits(f64::NAN), 0x7e00);
        assert_eq!(f16_to_f32(1), 2f32.powi(-24));
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        // a tie in the upper bits that the lower bits break: up, as numpy rounds it
        assert_eq!(f16_bits(1.0 + 2f64.powi(-11) + 2f64.powi(-40)), 0x3c01);
    }
}
