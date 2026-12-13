//! Python values as pytts's settings and YAML hold them, with `repr()`, `str()`, truth and `==`.

use num_bigint::BigInt;
use num_traits::{FromPrimitive, Zero};

use crate::num::float_repr;
use crate::text::{bytes_repr, str_repr};

/// A Python value.
#[derive(Debug, Clone)]
pub enum Py {
    None,
    Bool(bool),
    Int(BigInt),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
    List(Vec<Py>),
    Tuple(Vec<Py>),
    Dict(Dict),
    Date(Date),
    DateTime(DateTime),
}

/// A dict: insertion order, keys compared as Python compares them (`1 == 1.0 == True`).
#[derive(Debug, Clone, Default)]
pub struct Dict(pub Vec<(Py, Py)>);

/// `datetime.date`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

/// `datetime.datetime`, with a fixed offset in seconds when it has a zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    pub date: Date,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub micro: u32,
    pub tz: Option<i32>,
}

impl PartialEq for Py {
    fn eq(&self, other: &Py) -> bool {
        use Py::*;
        if let Some(same) = numbers_equal(self, other) {
            return same;
        }
        match (self, other) {
            (None, None) => true,
            (Str(a), Str(b)) => a == b,
            (Bytes(a), Bytes(b)) => a == b,
            (List(a), List(b)) | (Tuple(a), Tuple(b)) => a == b,
            (Dict(a), Dict(b)) => {
                a.0.len() == b.0.len() && a.0.iter().all(|(k, v)| b.get(k) == Some(v))
            }
            (Date(a), Date(b)) => a == b,
            (DateTime(a), DateTime(b)) => a == b,
            _ => false,
        }
    }
}

/// `a == b` when either is a number (bools are ints): exact, so `1 == 1.0 == True`. None when neither is.
fn numbers_equal(a: &Py, b: &Py) -> Option<bool> {
    let int = |v: &Py| match v {
        Py::Bool(b) => Some(BigInt::from(u8::from(*b))),
        Py::Int(i) => Some(i.clone()),
        _ => None,
    };
    match (a, b) {
        (Py::Float(x), Py::Float(y)) => Some(x == y),
        (Py::Float(x), o) | (o, Py::Float(x)) => {
            Some(int(o).is_some_and(|i| {
                x.is_finite() && x.fract() == 0.0 && BigInt::from_f64(*x) == Some(i)
            }))
        }
        _ => match (int(a), int(b)) {
            (Some(x), Some(y)) => Some(x == y),
            (None, None) => None,
            _ => Some(false),
        },
    }
}

impl Py {
    /// `bool(v)`.
    pub fn truthy(&self) -> bool {
        match self {
            Py::None => false,
            Py::Bool(b) => *b,
            Py::Int(i) => !i.is_zero(),
            Py::Float(f) => *f != 0.0,
            Py::Str(s) => !s.is_empty(),
            Py::Bytes(b) => !b.is_empty(),
            Py::List(v) | Py::Tuple(v) => !v.is_empty(),
            Py::Dict(d) => !d.0.is_empty(),
            Py::Date(_) | Py::DateTime(_) => true,
        }
    }

    pub fn str_value(&self) -> Option<&str> {
        match self {
            Py::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Python's name for the value's type, as error messages give it.
    pub fn type_name(&self) -> &'static str {
        match self {
            Py::None => "NoneType",
            Py::Bool(_) => "bool",
            Py::Int(_) => "int",
            Py::Float(_) => "float",
            Py::Str(_) => "str",
            Py::Bytes(_) => "bytes",
            Py::List(_) => "list",
            Py::Tuple(_) => "tuple",
            Py::Dict(_) => "dict",
            Py::Date(_) => "date",
            Py::DateTime(_) => "datetime",
        }
    }

    /// `repr(v)`.
    pub fn repr(&self) -> String {
        match self {
            Py::None => "None".into(),
            Py::Bool(true) => "True".into(),
            Py::Bool(false) => "False".into(),
            Py::Int(i) => i.to_string(),
            Py::Float(f) => float_repr(*f),
            Py::Str(s) => str_repr(s),
            Py::Bytes(b) => bytes_repr(b),
            Py::List(v) => format!("[{}]", join(v)),
            Py::Tuple(v) if v.len() == 1 => format!("({},)", v[0].repr()),
            Py::Tuple(v) => format!("({})", join(v)),
            Py::Dict(d) => {
                let items: Vec<String> =
                    d.0.iter()
                        .map(|(k, v)| format!("{}: {}", k.repr(), v.repr()))
                        .collect();
                format!("{{{}}}", items.join(", "))
            }
            Py::Date(d) => format!("datetime.date({}, {}, {})", d.year, d.month, d.day),
            Py::DateTime(t) => {
                let mut parts = vec![
                    t.date.year.to_string(),
                    t.date.month.to_string(),
                    t.date.day.to_string(),
                    t.hour.to_string(),
                    t.minute.to_string(),
                ];
                if t.second != 0 || t.micro != 0 {
                    parts.push(t.second.to_string());
                }
                if t.micro != 0 {
                    parts.push(t.micro.to_string());
                }
                let mut out = format!("datetime.datetime({}", parts.join(", "));
                if let Some(offset) = t.tz {
                    out.push_str(&format!(", tzinfo={}", timezone_repr(offset)));
                }
                out.push(')');
                out
            }
        }
    }

    /// `str(v)`.
    pub fn to_str(&self) -> String {
        match self {
            Py::Str(s) => s.clone(),
            Py::Date(d) => d.iso(),
            Py::DateTime(t) => t.iso(' '),
            other => other.repr(),
        }
    }
}

fn join(v: &[Py]) -> String {
    v.iter().map(Py::repr).collect::<Vec<_>>().join(", ")
}

fn timezone_repr(offset: i32) -> String {
    if offset == 0 {
        return "datetime.timezone.utc".into();
    }
    let days = offset.div_euclid(86400);
    let seconds = offset.rem_euclid(86400);
    let delta = match (days, seconds) {
        (0, s) => format!("seconds={s}"),
        (d, 0) => format!("days={d}"),
        (d, s) => format!("days={d}, seconds={s}"),
    };
    format!("datetime.timezone(datetime.timedelta({delta}))")
}

impl Date {
    /// `date.isoformat()`.
    pub fn iso(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl DateTime {
    /// `datetime.isoformat(sep)`.
    pub fn iso(&self, sep: char) -> String {
        let mut out = format!(
            "{}{sep}{:02}:{:02}:{:02}",
            self.date.iso(),
            self.hour,
            self.minute,
            self.second
        );
        if self.micro != 0 {
            out.push_str(&format!(".{:06}", self.micro));
        }
        if let Some(offset) = self.tz {
            let sign = if offset < 0 { '-' } else { '+' };
            let a = offset.unsigned_abs();
            out.push_str(&format!("{sign}{:02}:{:02}", a / 3600, a % 3600 / 60));
            if a % 60 != 0 {
                out.push_str(&format!(":{:02}", a % 60));
            }
        }
        out
    }
}

impl Dict {
    pub fn new() -> Dict {
        Dict(Vec::new())
    }

    pub fn get(&self, key: &Py) -> Option<&Py> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn get_str(&self, key: &str) -> Option<&Py> {
        self.0
            .iter()
            .find(|(k, _)| k.str_value() == Some(key))
            .map(|(_, v)| v)
    }

    /// `d[key] = value`: an equal key keeps its place and takes the value.
    pub fn insert(&mut self, key: Py, value: Py) {
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => self.0.push((key, value)),
        }
    }

    pub fn remove_str(&mut self, key: &str) -> Option<Py> {
        let i = self
            .0
            .iter()
            .position(|(k, _)| k.str_value() == Some(key))?;
        Some(self.0.remove(i).1)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &(Py, Py)> {
        self.0.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repr_and_str() {
        let v = Py::List(vec![
            Py::Int(1.into()),
            Py::Str("a".into()),
            Py::None,
            Py::Bool(true),
            Py::Float(2.0),
        ]);
        assert_eq!(v.to_str(), "[1, 'a', None, True, 2.0]");
        let t = DateTime {
            date: Date {
                year: 2024,
                month: 1,
                day: 31,
            },
            hour: 10,
            minute: 0,
            second: 0,
            micro: 0,
            tz: Some(0),
        };
        assert_eq!(Py::DateTime(t).to_str(), "2024-01-31 10:00:00+00:00");
        assert_eq!(
            Py::DateTime(t).repr(),
            "datetime.datetime(2024, 1, 31, 10, 0, tzinfo=datetime.timezone.utc)"
        );
        assert_eq!(Py::Int(1.into()), Py::Bool(true));
        assert_eq!(Py::Float(1.0), Py::Int(1.into()));
    }
}
