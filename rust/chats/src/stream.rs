//! JSON read a value at a time: a list's items one by one, or one value after another (JSON Lines).

use std::cell::Cell;
use std::io::{BufReader, Read};

use fusion_notes::Trouble;
use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

struct Counted<'a> {
    r: &'a mut dyn Read,
    n: &'a Cell<u64>,
}

impl Read for Counted<'_> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let k = self.r.read(b)?;
        self.n.set(self.n.get() + k as u64);
        Ok(k)
    }
}

/// Leaves a mark at the start of the file out, which JSON has no room for.
fn start(r: &mut BufReader<Counted<'_>>) -> std::io::Result<()> {
    use std::io::BufRead as _;
    if r.fill_buf()?.starts_with(&[0xef, 0xbb, 0xbf]) {
        r.consume(3);
    }
    Ok(())
}

struct Each<'a, 'n> {
    each: &'a mut dyn FnMut(Value, u64) -> bool,
    n: &'n Cell<u64>,
    stopped: &'a mut bool,
}

impl<'de> DeserializeSeed<'de> for Each<'_, '_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Each<'_, '_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a list of conversations, or one")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<(), A::Error> {
        while let Some(v) = a.next_element::<Value>()? {
            if !(self.each)(v, self.n.get()) {
                *self.stopped = true;
                return Err(serde::de::Error::custom("stopped"));
            }
        }
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<(), A::Error> {
        let mut m = Map::new();
        while let Some((k, v)) = a.next_entry::<String, Value>()? {
            m.insert(k, v);
        }
        if !(self.each)(Value::Object(m), self.n.get()) {
            *self.stopped = true;
            return Err(serde::de::Error::custom("stopped"));
        }
        Ok(())
    }

    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }
}

/// Every value in the file, with how many bytes were read by then. What came before a break in the file is kept.
pub fn values(r: &mut dyn Read, each: &mut dyn FnMut(Value, u64) -> bool) -> Result<(), Trouble> {
    let n = Cell::new(0);
    let mut r = BufReader::with_capacity(256 * 1024, Counted { r, n: &n });
    let bad = |e: &dyn std::fmt::Display| {
        Trouble::This(format!(
            "it can't be read any further ({e}). It may not have come down whole: download it again"
        ))
    };
    start(&mut r).map_err(|e| bad(&e))?;
    let mut d = serde_json::Deserializer::from_reader(r);
    while d.end().is_err() {
        let mut stopped = false;
        let seed = Each {
            each,
            n: &n,
            stopped: &mut stopped,
        };
        match seed.deserialize(&mut d) {
            Ok(()) => {}
            Err(_) if stopped => return Err(Trouble::Stopped),
            Err(e) => return Err(bad(&e)),
        }
    }
    Ok(())
}
