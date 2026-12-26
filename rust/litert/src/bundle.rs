//! MediaPipe's bundles: `.task` (a zip whose files are stored as they are), `.xpak` (the mask tracker's parts) and
//! `.litertlm` (a small language model with its word list and chat template).

use crate::flat::Table;
use crate::{Error, Result};

fn damaged() -> Error {
    Error("the model bundle is damaged".into())
}

fn u16_at(b: &[u8], at: usize) -> Result<usize> {
    let c = b.get(at..at + 2).ok_or_else(damaged)?;
    Ok(usize::from(u16::from_le_bytes([c[0], c[1]])))
}

fn u32_at(b: &[u8], at: usize) -> Result<usize> {
    let c = b.get(at..at + 4).ok_or_else(damaged)?;
    Ok(u32::from_le_bytes([c[0], c[1], c[2], c[3]]) as usize)
}

/// The parts of a bundle of any of the three kinds: their names and bytes.
pub fn files(b: &[u8]) -> Result<Vec<(String, &[u8])>> {
    if b.starts_with(b"XPAK") {
        xpak(b)
    } else if b.starts_with(b"LITERTLM") {
        litertlm(b)
    } else {
        zip(b)
    }
}

/// The files in a `.task` bundle.
fn zip(b: &[u8]) -> Result<Vec<(String, &[u8])>> {
    // the end record is in the last 64 KB
    let from = b.len().saturating_sub(65_557);
    let end = b
        .get(from..)
        .and_then(|tail| tail.windows(4).rposition(|w| w == b"PK\x05\x06"))
        .map(|i| from + i)
        .ok_or_else(|| Error("this isn't a MediaPipe bundle".into()))?;
    let mut at = u32_at(b, end + 16)?;
    let mut out = Vec::new();
    for _ in 0..u16_at(b, end + 10)? {
        if b.get(at..at + 4) != Some(b"PK\x01\x02") {
            return Err(damaged());
        }
        if u16_at(b, at + 10)? != 0 {
            return Err(Error(
                "the model bundle is compressed in a way Fusion can't read".into(),
            ));
        }
        let size = u32_at(b, at + 24)?;
        let (name, extra, comment) = (
            u16_at(b, at + 28)?,
            u16_at(b, at + 30)?,
            u16_at(b, at + 32)?,
        );
        let local = u32_at(b, at + 42)?;
        let start = local + 30 + u16_at(b, local + 26)? + u16_at(b, local + 28)?;
        out.push((
            String::from_utf8_lossy(b.get(at + 46..at + 46 + name).ok_or_else(damaged)?)
                .into_owned(),
            b.get(start..start.checked_add(size).ok_or_else(damaged)?)
                .ok_or_else(damaged)?,
        ));
        at += 46 + name + extra + comment;
    }
    Ok(out)
}

/// The file at `path` in a `.task` bundle, a bundle inside it opened too (`hand_landmarker.task/hand_detector.tflite`).
pub fn file<'a>(b: &'a [u8], path: &str) -> Result<&'a [u8]> {
    let missing = || Error(format!("the model bundle has no {path}"));
    let all = files(b)?;
    if let Some((_, f)) = all.iter().find(|(n, _)| n == path) {
        return Ok(f);
    }
    let (first, rest) = path.split_once('/').ok_or_else(missing)?;
    let (_, inner) = all.iter().find(|(n, _)| n == first).ok_or_else(missing)?;
    file(inner, rest)
}

/// A protobuf message's fields: their numbers, whole-number values and bytes.
fn fields(b: &[u8]) -> Result<Vec<(u64, u64, &[u8])>> {
    let mut at = 0;
    let varint = |at: &mut usize| -> Result<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let c = *b.get(*at).ok_or_else(damaged)?;
            *at += 1;
            v |= u64::from(c & 0x7f) << shift;
            if c & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(damaged())
    };
    let mut out = Vec::new();
    while at < b.len() {
        let key = varint(&mut at)?;
        let (mut n, mut data): (u64, &[u8]) = (0, &[]);
        let take = |at: &mut usize, len: usize| -> Result<&[u8]> {
            let end = at.checked_add(len).ok_or_else(damaged)?;
            let s = b.get(*at..end).ok_or_else(damaged)?;
            *at = end;
            Ok(s)
        };
        match key & 7 {
            0 => n = varint(&mut at)?,
            1 => {
                data = take(&mut at, 8)?;
                n = data.iter().rev().fold(0, |a, c| a << 8 | u64::from(*c));
            }
            2 => {
                let len = varint(&mut at)? as usize;
                data = take(&mut at, len)?;
            }
            5 => {
                data = take(&mut at, 4)?;
                n = data.iter().rev().fold(0, |a, c| a << 8 | u64::from(*c));
            }
            _ => return Err(damaged()),
        }
        out.push((key >> 3, n, data));
    }
    Ok(out)
}

/// The parts of an `.xpak` bundle: after `XPAK` and the header's length (4 bytes), a header naming each part with
/// where it starts in the file and its length.
fn xpak(b: &[u8]) -> Result<Vec<(String, &[u8])>> {
    if b.get(..4) != Some(b"XPAK") {
        return Err(Error("this isn't a mask tracker bundle".into()));
    }
    let len = u32_at(b, 4)?;
    let header = b.get(8..8 + len).ok_or_else(damaged)?;
    let mut out = Vec::new();
    for (id, _, entry) in fields(header)? {
        if id != 3 {
            continue;
        }
        let (mut name, mut start, mut size) = (String::new(), 0usize, 0usize);
        for (id, _, data) in fields(entry)? {
            match id {
                1 => name = String::from_utf8_lossy(data).into_owned(),
                2 => {
                    for (id, n, _) in fields(data)? {
                        match id {
                            1 => start = n as usize,
                            2 => size = n as usize,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        let end = start.checked_add(size).ok_or_else(damaged)?;
        out.push((name, b.get(start..end).ok_or_else(damaged)?));
    }
    Ok(out)
}

/// The parts of a `.litertlm` file. Its header (a FlatBuffer from byte 32 to the place byte 24 names) lists each part
/// with its kind and where it starts and ends.
fn litertlm(b: &[u8]) -> Result<Vec<(String, &[u8])>> {
    let header = b.get(32..u32_at(b, 24)?).ok_or_else(damaged)?;
    let parts = Table::root(header)?
        .table(1)?
        .ok_or_else(damaged)?
        .vector(0)?;
    let mut out = Vec::new();
    for part in parts.tables()? {
        let name = match part.i8(3)? {
            3 => "model.tflite",
            4 => "vocabulary.spm",
            5 => "settings.pb",
            _ => continue,
        };
        let (from, to) = (part.u64(1)? as usize, part.u64(2)? as usize);
        out.push((name.to_string(), b.get(from..to).ok_or_else(damaged)?));
    }
    Ok(out)
}

/// A stored table of numbers (TensorFlow's `TensorProto`): its shape and its floats.
pub fn tensor(b: &[u8]) -> Result<(Vec<usize>, Vec<f32>)> {
    let (mut shape, mut v) = (Vec::new(), Vec::new());
    for (id, _, data) in fields(b)? {
        match id {
            2 => {
                for (_, _, dim) in fields(data)?.into_iter().filter(|f| f.0 == 2) {
                    shape.push(fields(dim)?.iter().find(|f| f.0 == 1).map_or(0, |f| f.1) as usize);
                }
            }
            4 => {
                v = data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f32::from_le_bytes(*c))
                    .collect();
            }
            _ => {}
        }
    }
    if v.len() != shape.iter().product::<usize>() {
        return Err(damaged());
    }
    Ok((shape, v))
}

/// The resting face a face bundle keeps, to measure how a head is turned.
pub struct RestingFace {
    /// x, y and z of each of its points, in centimetres.
    pub mesh: Vec<f32>,
    /// The points to measure with, and how much each counts.
    pub points: Vec<f32>,
    pub weights: Vec<f32>,
}

/// Reads a face bundle's `geometry_pipeline_metadata` part.
pub fn resting_face(b: &[u8]) -> Result<RestingFace> {
    let mut out = RestingFace {
        mesh: Vec::new(),
        points: Vec::new(),
        weights: Vec::new(),
    };
    let float = |n: u64| f32::from_bits(n as u32);
    for (id, _, data) in fields(b)? {
        match id {
            1 => {
                // each point has its place (3 numbers), then its place on a flat picture of the face (2)
                let all: Vec<f32> = fields(data)?
                    .iter()
                    .filter(|f| f.0 == 3)
                    .map(|f| float(f.1))
                    .collect();
                out.mesh = all
                    .chunks(5)
                    .flat_map(|v| v.iter().take(3).copied())
                    .collect();
            }
            2 => {
                let part = fields(data)?;
                let one = |id| part.iter().find(|f| f.0 == id).map_or(0, |f| f.1);
                out.points.push(one(1) as f32);
                out.weights.push(float(one(2)));
            }
            _ => {}
        }
    }
    if out.points.is_empty() || !out.mesh.len().is_multiple_of(3) {
        return Err(damaged());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_of_numbers_keeps_its_shape() {
        // shape [1, 2], then the two floats
        let mut b = vec![
            0x08, 1, 0x12, 8, 0x12, 2, 0x08, 1, 0x12, 2, 0x08, 2, 0x22, 8,
        ];
        b.extend(1.5f32.to_le_bytes());
        b.extend((-2.0f32).to_le_bytes());
        assert_eq!(tensor(&b).unwrap(), (vec![1, 2], vec![1.5, -2.0]));
        assert!(tensor(&b[..b.len() - 1]).is_err());
    }

    #[test]
    fn an_xpak_gives_its_parts() {
        // one part, "a", at 40, 3 bytes long
        let entry = [&[
            0x0a, 1, b'a', 0x12, 11, 0x09, 40, 0, 0, 0, 0, 0, 0, 0, 0x10, 3,
        ][..]]
        .concat();
        let mut b = b"XPAK".to_vec();
        b.extend((entry.len() as u32 + 2).to_le_bytes());
        b.extend([0x1a, entry.len() as u8]);
        b.extend(&entry);
        b.resize(40, 0);
        b.extend(b"xyz");
        assert_eq!(file(&b, "a").unwrap(), b"xyz");
        assert!(file(&b[..41], "a").is_err());
    }

    /// The real bundles, when they are at hand.
    #[test]
    fn real_bundles_open() {
        let Some(dir) = std::env::var_os("FUSION_LITERT_DIR").map(std::path::PathBuf::from) else {
            return;
        };
        let names = |f: &str| -> Vec<String> {
            let b = std::fs::read(dir.join(f)).unwrap();
            files(&b).unwrap().into_iter().map(|p| p.0).collect()
        };
        let lm = std::fs::read(dir.join("proofread_quant_200m.litertlm")).unwrap();
        assert_eq!(&file(&lm, "model.tflite").unwrap()[4..8], b"TFL3");
        println!("{:?}", names("proofread_quant_200m.litertlm"));
        println!("{:?}", names("gesture_recognizer.task"));
        let edge = std::fs::read(dir.join("edgetam_S512_m2_fp16.task")).unwrap();
        let t = tensor(file(&edge, "mask_tracker.xpak/vision_pos_enc.pb").unwrap()).unwrap();
        assert_eq!(t.0, [1, 32, 32, 256]);
    }
}
