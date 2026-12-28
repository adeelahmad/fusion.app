//! Waveforms (waveform.py): the loudness outline of a recording (peaks per slice of time, 0-255)
//! for the players, worked out once with ffmpeg at a low sample rate and kept in the catalogue
//! (peaks table) until the file changes. The arithmetic is NumPy's: float32 throughout, the 99.5th
//! percentile by its linear method.

use std::io::Read;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;

use crate::db::{self, at};
use crate::py::{dict, float, int};

/// Samples per second read: plenty for an outline.
pub const RATE: f64 = 2000.0;

/// `np.percentile(x, 99.5)` of float32 values (NumPy 2.4: the index in float64, the
/// interpolation in float32).
pub fn percentile_995(x: &[f32]) -> f32 {
    let mut sorted = x.to_vec();
    sorted.sort_by(f32::total_cmp);
    let n = sorted.len();
    let vi = (n as f64 - 1.0) * (99.5 / 100.0);
    let (prev, next, prev_at) = if vi >= n as f64 - 1.0 {
        (n - 1, n - 1, -1.0)
    } else {
        let p = vi.floor();
        (p as usize, p as usize + 1, p)
    };
    let t = vi - prev_at;
    let (a, b) = (sorted[prev], sorted[next]);
    let diff = b - a;
    if t >= 0.5 {
        b - diff * ((1.0 - t) as f32)
    } else {
        a + diff * (t as f32)
    }
}

/// The outline of the samples (`compute`'s arithmetic, given ffmpeg's output).
pub fn outline(pcm: &[u8], n: usize, duration: Option<f64>) -> Vec<u8> {
    let x: Vec<f32> = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)).abs())
        .collect();
    let peaks: Vec<f32> = match duration.filter(|&d| d > 0.0) {
        Some(d) => {
            let per = ((d * RATE / n as f64) as i64 + 1).max(1) as usize;
            let mut peaks = vec![0f32; n];
            for (i, v) in x.iter().enumerate() {
                let idx = (i / per).min(n - 1);
                if *v > peaks[idx] {
                    peaks[idx] = *v;
                }
            }
            let pos = x.len();
            let used = if pos > 0 { n.min(pos / per + 1) } else { 0 };
            peaks.truncate(used);
            peaks
        }
        None => {
            if x.is_empty() {
                return Vec::new();
            }
            let per = (x.len() / n).max(1);
            let cut = x.len() / per * per;
            x[..cut]
                .chunks(per)
                .map(|c| c.iter().copied().fold(f32::NEG_INFINITY, f32::max))
                .collect()
        }
    };
    if peaks.is_empty() {
        return Vec::new();
    }
    let mut top = f64::from(percentile_995(&peaks));
    if top == 0.0 {
        top = f64::from(peaks.iter().copied().fold(f32::NEG_INFINITY, f32::max));
    }
    if top == 0.0 {
        top = 1.0;
    }
    let top = top as f32;
    peaks
        .iter()
        .map(|p| (p / top * 255.0).clamp(0.0, 255.0) as u8)
        .collect()
}

/// `compute(path, n, duration)`: ffmpeg's mono s16 at 2 kHz, outlined.
pub fn compute(ffmpeg: &str, path: &str, n: usize, duration: Option<f64>) -> Result<Vec<u8>> {
    use std::process::{Command, Stdio};
    let rate = format!("{}", RATE as i64);
    let served = crate::vault::served(path)?;
    let mut child = Command::new(ffmpeg)
        .args(["-nostdin", "-hide_banner", "-v", "error", "-i"])
        .arg(served.source())
        .args(["-vn", "-ac", "1", "-ar", &rate, "-f", "s16le", "-"])
        .env("PATH", crate::tools::path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| fusion_config::path::os_error(&e, ffmpeg))?;
    let mut pcm = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_end(&mut pcm);
    }
    let _ = child.wait();
    Ok(outline(&pcm, n, duration))
}

/// [`compute`] with no ffmpeg.
pub fn compute_here(path: &str, n: usize, duration: Option<f64>) -> Result<Vec<u8>> {
    let mut pcm = Vec::new();
    crate::decode::mono_i16(std::path::Path::new(path), RATE as u32, &mut |x| {
        pcm.extend(x.iter().flat_map(|v| v.to_le_bytes()));
        Ok(())
    })?;
    Ok(outline(&pcm, n, duration))
}

/// `get(store, media_id, n, compute_missing)`: from the catalogue when it's still right for the
/// file, else worked out now (and kept); None when there is nothing to show.
pub fn get(
    st: &Arc<Store>,
    media_id: i64,
    n: i64,
    compute_missing: bool,
    ffmpeg: &str,
) -> Result<Option<Py>> {
    get_from(st, media_id, n, compute_missing, ffmpeg, &|| Ok(None))
}

/// [`get`], and when the file isn't here, worked out from where `elsewhere` says it can be read (the
/// copy in a store, through `rclone serve`): the recording's page draws its waveform from the copy too.
pub fn get_from(
    st: &Arc<Store>,
    media_id: i64,
    n: i64,
    compute_missing: bool,
    ffmpeg: &str,
    elsewhere: &dyn Fn() -> Result<Option<String>>,
) -> Result<Option<Py>> {
    let id = [int(media_id)];
    let Some(m) = db::one(
        st,
        "SELECT path, size, mtime_ns, duration FROM media WHERE id = ?",
        &id,
    )?
    else {
        return Err(db::lookup_error(format!("no recording #{media_id}")));
    };
    let row = db::one(
        st,
        "SELECT n, data, size, mtime_ns FROM peaks WHERE media_id = ?",
        &id,
    )?;
    if let Some(r) = &row
        && at(r, "size") == at(&m, "size")
        && at(r, "mtime_ns") == at(&m, "mtime_ns")
        && db::i(at(r, "n")) == Some(n)
        && at(r, "data").truthy()
    {
        let peaks = crate::py::iter_or_empty(Some(at(r, "data")))?;
        return Ok(Some(dict([
            ("n", int(n)),
            ("peaks", Py::List(peaks)),
            ("duration", at(&m, "duration").clone()),
        ])));
    }
    if !compute_missing {
        return Ok(None);
    }
    let mut path = at(&m, "path").to_str();
    if !fusion_config::path::is_file(&path) {
        match elsewhere()? {
            Some(src) => path = src,
            None => return Ok(None),
        }
    }
    let duration = crate::py::number(at(&m, "duration"));
    let n_peaks = usize::try_from(n).unwrap_or(1).max(1);
    // with no ffmpeg here yet, most sound is read in the program; ffmpeg is fetched for what's left
    let own = if crate::tools::find("ffmpeg", ffmpeg).is_none() {
        compute_here(&path, n_peaks, duration).ok()
    } else {
        None
    };
    let peaks = match own {
        Some(p) => p,
        None => compute(
            &crate::tools::need_ffmpeg(ffmpeg)?,
            &path,
            n_peaks,
            duration,
        )?,
    };
    if peaks.is_empty() {
        return Ok(None);
    }
    db::exec(
        st,
        "INSERT INTO peaks(media_id, n, data, size, mtime_ns, made) VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(media_id) DO UPDATE SET n = excluded.n, data = excluded.data, size = excluded.size, \
         mtime_ns = excluded.mtime_ns, made = excluded.made",
        &[
            int(media_id),
            int(n),
            Py::Bytes(peaks.clone()),
            at(&m, "size").clone(),
            at(&m, "mtime_ns").clone(),
            float(fusion_catalogue::clock::time()),
        ],
    )?;
    db::commit(st)?;
    Ok(Some(dict([
        ("n", int(peaks.len() as i64)),
        (
            "peaks",
            Py::List(peaks.iter().map(|&p| int(i64::from(p))).collect()),
        ),
        ("duration", at(&m, "duration").clone()),
    ])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_as_numpy() {
        // np.percentile(np.array([1, 2, 3, 4], np.float32), 99.5) == 3.985
        assert_eq!(percentile_995(&[1.0, 2.0, 3.0, 4.0]), 3.985_f32);
        assert_eq!(percentile_995(&[7.0]), 7.0);
        let pcm: Vec<u8> = [100i16, -200, 300, -32768]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        assert_eq!(outline(&pcm, 2, None), vec![1, 255]);
    }
}
