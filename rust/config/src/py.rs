//! The Python operations settings.py does on values whose type it doesn't check: string methods,
//! `or`, iterating, `max`/`min`/`//` on numbers, and `int()`/`float()`, each with the error Python
//! raises for a value of the wrong type.

use std::cmp::Ordering;

use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{FromPrimitive, ToPrimitive, Zero};
use pycompat::{Py, float_from_str, int_from_float, int_from_str};

use crate::{PyError, Result};

pub fn attribute_error(v: &Py, attr: &str) -> PyError {
    PyError::new(
        "AttributeError",
        format!("'{}' object has no attribute '{attr}'", v.type_name()),
    )
}

/// The text of a str, for calling one of its methods (`attr`): AttributeError for anything else.
pub fn text<'a>(v: &'a Py, attr: &str) -> Result<&'a str> {
    v.str_value().ok_or_else(|| attribute_error(v, attr))
}

/// A path argument (`os.path.expanduser(v)`): TypeError for anything but a str.
pub fn fspath(v: &Py) -> Result<&str> {
    v.str_value().ok_or_else(|| {
        PyError::new(
            "TypeError",
            format!(
                "expected str, bytes or os.PathLike object, not {}",
                v.type_name()
            ),
        )
    })
}

/// `v.lower()`.
pub fn lower(v: &Py) -> Result<String> {
    text(v, "lower").map(pycompat::lower)
}

/// `v.strip()`.
pub fn strip(v: &Py) -> Result<String> {
    text(v, "strip").map(|s| pycompat::strip(s).to_string())
}

/// `a or b`.
pub fn or<'a>(a: &'a Py, b: &'a Py) -> &'a Py {
    if a.truthy() { a } else { b }
}

pub fn s(text: &str) -> Py {
    Py::Str(text.to_string())
}

/// `for x in v`: a list's or tuple's items, a str's characters, a dict's keys.
pub fn iterate(v: &Py) -> Result<Vec<Py>> {
    match v {
        Py::List(items) | Py::Tuple(items) => Ok(items.clone()),
        Py::Str(t) => Ok(t.chars().map(|c| Py::Str(c.to_string())).collect()),
        Py::Dict(d) => Ok(d.iter().map(|(k, _)| k.clone()).collect()),
        other => Err(PyError::new(
            "TypeError",
            format!("'{}' object is not iterable", other.type_name()),
        )),
    }
}

/// `x in some_dict`: TypeError for a list or dict.
pub fn hashable(v: &Py) -> Result<()> {
    match v {
        Py::List(_) | Py::Dict(_) => Err(PyError::new(
            "TypeError",
            format!("unhashable type: '{}'", v.type_name()),
        )),
        _ => Ok(()),
    }
}

enum Num {
    Int(BigInt),
    Float(f64),
}

fn num(v: &Py) -> Option<Num> {
    match v {
        Py::Bool(b) => Some(Num::Int(BigInt::from(u8::from(*b)))),
        Py::Int(i) => Some(Num::Int(i.clone())),
        Py::Float(f) => Some(Num::Float(*f)),
        _ => None,
    }
}

/// An int against a float, exactly (Python doesn't round the int first).
fn int_vs_float(i: &BigInt, f: f64) -> Option<Ordering> {
    if f.is_nan() {
        return None;
    }
    if f.is_infinite() {
        return Some(if f > 0.0 {
            Ordering::Less
        } else {
            Ordering::Greater
        });
    }
    let floor = BigInt::from_f64(f.floor())?;
    Some(match i.cmp(&floor) {
        Ordering::Equal if f.fract() != 0.0 => Ordering::Less,
        other => other,
    })
}

fn compare(a: &Py, b: &Py, op: &str) -> Result<Option<Ordering>> {
    let unsupported = || {
        PyError::new(
            "TypeError",
            format!(
                "'{op}' not supported between instances of '{}' and '{}'",
                a.type_name(),
                b.type_name()
            ),
        )
    };
    Ok(
        match (
            num(a).ok_or_else(unsupported)?,
            num(b).ok_or_else(unsupported)?,
        ) {
            (Num::Int(x), Num::Int(y)) => Some(x.cmp(&y)),
            (Num::Float(x), Num::Float(y)) => x.partial_cmp(&y),
            (Num::Int(x), Num::Float(y)) => int_vs_float(&x, y),
            (Num::Float(x), Num::Int(y)) => int_vs_float(&y, x).map(Ordering::reverse),
        },
    )
}

/// `max(first, other)`: `other` only when it is greater.
pub fn max(first: Py, other: &Py) -> Result<Py> {
    Ok(if compare(other, &first, ">")? == Some(Ordering::Greater) {
        other.clone()
    } else {
        first
    })
}

/// `min(first, other)`: `other` only when it is less.
pub fn min(first: Py, other: &Py) -> Result<Py> {
    Ok(if compare(other, &first, "<")? == Some(Ordering::Less) {
        other.clone()
    } else {
        first
    })
}

fn to_f64(i: &BigInt) -> Result<f64> {
    i.to_f64()
        .filter(|f| f.is_finite())
        .ok_or_else(|| PyError::new("OverflowError", "int too large to convert to float"))
}

/// `v / d` for a float `d` (a literal of the original's): TypeError for what isn't a number.
pub fn true_div_float(v: &Py, d: f64) -> Result<f64> {
    let x = match v {
        Py::Bool(b) => f64::from(u8::from(*b)),
        Py::Int(i) => to_f64(i)?,
        Py::Float(f) => *f,
        other => {
            return Err(PyError::new(
                "TypeError",
                format!(
                    "unsupported operand type(s) for /: '{}' and 'float'",
                    other.type_name()
                ),
            ));
        }
    };
    if d == 0.0 {
        return Err(PyError::new("ZeroDivisionError", "float division by zero"));
    }
    Ok(x / d)
}

/// `a // b` for numbers.
pub fn floordiv(a: &Py, b: &Py) -> Result<Py> {
    let unsupported = || {
        PyError::new(
            "TypeError",
            format!(
                "unsupported operand type(s) for //: '{}' and '{}'",
                a.type_name(),
                b.type_name()
            ),
        )
    };
    match (
        num(a).ok_or_else(unsupported)?,
        num(b).ok_or_else(unsupported)?,
    ) {
        (Num::Int(x), Num::Int(y)) => {
            if y.is_zero() {
                return Err(PyError::new(
                    "ZeroDivisionError",
                    "integer division or modulo by zero",
                ));
            }
            Ok(Py::Int(x.div_floor(&y)))
        }
        (x, y) => {
            let f = |n: Num| match n {
                Num::Int(i) => to_f64(&i),
                Num::Float(f) => Ok(f),
            };
            let (vx, wx) = (f(x)?, f(y)?);
            if wx == 0.0 {
                return Err(PyError::new(
                    "ZeroDivisionError",
                    "float floor division by zero",
                ));
            }
            Ok(Py::Float(float_floor_div(vx, wx)))
        }
    }
}

/// CPython's `_float_div_mod`, the quotient half.
fn float_floor_div(vx: f64, wx: f64) -> f64 {
    let modulo = vx % wx;
    let mut div = (vx - modulo) / wx;
    if modulo != 0.0 && ((wx < 0.0) != (modulo < 0.0)) {
        div -= 1.0;
    }
    if div != 0.0 {
        let mut floordiv = div.floor();
        if div - floordiv > 0.5 {
            floordiv += 1.0;
        }
        floordiv
    } else {
        0.0_f64.copysign(vx / wx)
    }
}

/// `int(v)`.
pub fn int(v: &Py) -> Result<Py> {
    match v {
        Py::Bool(b) => Ok(Py::Int(BigInt::from(u8::from(*b)))),
        Py::Int(i) => Ok(Py::Int(i.clone())),
        Py::Float(f) => int_from_float(*f)
            .map(Py::Int)
            .map_err(|e| PyError::parse(&e, "ValueError")),
        Py::Str(t) => int_from_str(t)
            .map(Py::Int)
            .map_err(|e| PyError::new("ValueError", e)),
        other => Err(PyError::new(
            "TypeError",
            format!(
                "int() argument must be a string, a bytes-like object or a real number, not '{}'",
                other.type_name()
            ),
        )),
    }
}

/// `float(v)`.
pub fn float(v: &Py) -> Result<Py> {
    match v {
        Py::Bool(b) => Ok(Py::Float(if *b { 1.0 } else { 0.0 })),
        Py::Int(i) => to_f64(i).map(Py::Float),
        Py::Float(f) => Ok(Py::Float(*f)),
        Py::Str(t) => float_from_str(t)
            .map(Py::Float)
            .map_err(|e| PyError::new("ValueError", e)),
        other => Err(PyError::new(
            "TypeError",
            format!(
                "float() argument must be a string or a real number, not '{}'",
                other.type_name()
            ),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_as_python() {
        let one = Py::Int(1.into());
        assert_eq!(max(one.clone(), &Py::Float(2.5)).unwrap(), Py::Float(2.5));
        assert!(matches!(
            max(one.clone(), &Py::Float(1.0)).unwrap(),
            Py::Int(_)
        ));
        assert!(matches!(
            max(one.clone(), &Py::Bool(true)).unwrap(),
            Py::Int(_)
        ));
        assert_eq!(max(one.clone(), &s("x")).unwrap_err().kind, "TypeError");
        assert_eq!(
            floordiv(&Py::Int(4.into()), &Py::Float(2.5)).unwrap(),
            Py::Float(1.0)
        );
        assert_eq!(
            floordiv(&Py::Int(4.into()), &Py::Float(f64::INFINITY)).unwrap(),
            Py::Float(0.0)
        );
        assert_eq!(
            floordiv(&Py::Int(7.into()), &Py::Int(2.into())).unwrap(),
            Py::Int(3.into())
        );
        assert_eq!(
            int(&Py::Float(f64::INFINITY)).unwrap_err().kind,
            "OverflowError"
        );
        assert_eq!(int(&Py::Float(-0.5)).unwrap(), Py::Int(0.into()));
        assert_eq!(float(&Py::None).unwrap_err().kind, "TypeError");
    }
}
