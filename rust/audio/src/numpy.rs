//! The few numpy operations `quality()` uses, computed the way numpy 2.x computes them, so the measurements
//! stored for every recording come out as the original's: `np.add.reduce`'s pairwise summation (sums and
//! means), `np.percentile`'s default 'linear' method, `np.median`, `np.searchsorted`, `np.hanning` and
//! `np.fft.rfftfreq`, and Python's own `round()`, `max()` and `min()` on floats.

/// numpy's `pairwise_sum` (numpy/_core/src/umath/loops_utils.h.src): fewer than 8 values one by one,
/// up to 128 with eight accumulators, more split in two at a multiple of 8.
fn pairwise(a: &[f64]) -> f64 {
    let n = a.len();
    if n < 8 {
        let mut res = 0.0;
        for &v in a {
            res += v;
        }
        res
    } else if n <= 128 {
        let mut r = [a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7]];
        let mut i = 8;
        while i < n - n % 8 {
            for (k, acc) in r.iter_mut().enumerate() {
                *acc += a[i + k];
            }
            i += 8;
        }
        let mut res = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
        while i < n {
            res += a[i];
            i += 1;
        }
        res
    } else {
        let mut n2 = n / 2;
        n2 -= n2 % 8;
        pairwise(&a[..n2]) + pairwise(&a[n2..])
    }
}

/// `np.add.reduce(a)` of a contiguous float64 array: the identity, then numpy's pairwise sum.
pub fn sum(a: &[f64]) -> f64 {
    0.0 + pairwise(a)
}

/// `np.mean(a)` of a float64 array (NaN for an empty one, as numpy gives with a warning).
pub fn mean(a: &[f64]) -> f64 {
    sum(a) / a.len() as f64
}

/// numpy's sort order for floats: NaN after everything else.
fn less(a: f64, b: f64) -> bool {
    a < b || (b.is_nan() && !a.is_nan())
}

fn sorted(a: &[f64]) -> Vec<f64> {
    let mut v = a.to_vec();
    v.sort_by(|x, y| {
        if less(*x, *y) {
            std::cmp::Ordering::Less
        } else if less(*y, *x) {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    });
    v
}

/// numpy's `_lerp(a, b, t)`: `a + (b - a) * t`, or `b - (b - a) * (1 - t)` from t = 0.5 on.
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    let diff = b - a;
    if t >= 0.5 {
        b - diff * (1.0 - t)
    } else {
        a + diff * t
    }
}

/// `np.percentile(a, q)` of a non-empty float64 array, method 'linear' (Hyndman and Fan's 7th): the
/// virtual index `(n - 1) * (q / 100)`, its neighbours in the sorted array, `_lerp` between them; NaN when
/// the array holds one.
pub fn percentile(a: &[f64], q: f64) -> f64 {
    let n = a.len();
    if n == 0 {
        return f64::NAN;
    }
    let s = sorted(a);
    let at = |i: i64| -> f64 {
        let i = if i < 0 { i + n as i64 } else { i };
        s[i.clamp(0, n as i64 - 1) as usize]
    };
    let virtual_index = (n as f64 - 1.0) * (q / 100.0);
    let mut previous = virtual_index.floor();
    let mut next = previous + 1.0;
    if virtual_index >= n as f64 - 1.0 {
        previous = -1.0;
        next = -1.0;
    }
    if virtual_index < 0.0 {
        previous = 0.0;
        next = 0.0;
    }
    if virtual_index.is_nan() {
        previous = -1.0;
        next = -1.0;
    }
    let gamma = virtual_index - previous;
    let result = lerp(at(previous as i64), at(next as i64), gamma);
    if s[n - 1].is_nan() { s[n - 1] } else { result }
}

/// `np.median(a)` of a float64 array: the middle value, or the mean of the middle two; NaN when the
/// array holds one (and for an empty one).
pub fn median(a: &[f64]) -> f64 {
    let n = a.len();
    if n == 0 {
        return f64::NAN;
    }
    let s = sorted(a);
    if s[n - 1].is_nan() {
        return f64::NAN;
    }
    let half = n / 2;
    if n % 2 == 1 {
        mean(&s[half..=half])
    } else {
        mean(&s[half - 1..=half])
    }
}

/// `arr.max()` of a non-empty float64 array: NaN as soon as there's one.
pub fn max(a: &[f64]) -> Option<f64> {
    let mut it = a.iter().copied();
    let mut best = it.next()?;
    for v in it {
        if best.is_nan() {
            break;
        }
        if v > best || v.is_nan() {
            best = v;
        }
    }
    Some(best)
}

/// `np.searchsorted(a, v)` (side 'left') on a sorted float64 array: the first index whose value isn't
/// less than v, in numpy's order (NaN last).
pub fn searchsorted(a: &[f64], v: f64) -> usize {
    let (mut lo, mut hi) = (0usize, a.len());
    while lo < hi {
        let mid = lo + ((hi - lo) >> 1);
        if less(a[mid], v) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// `np.hanning(m)`: `0.5 + 0.5 * cos(pi * n / (m - 1))` for n = 1-m, 3-m, ..., m-1.
pub fn hanning(m: usize) -> Vec<f64> {
    if m < 1 {
        return Vec::new();
    }
    if m == 1 {
        return vec![1.0];
    }
    let mf = m as f64;
    (0..m)
        .map(|i| {
            let n = (1.0 - mf) + (i as f64) * 2.0;
            0.5 + 0.5 * (std::f64::consts::PI * n / (mf - 1.0)).cos()
        })
        .collect()
}

/// `np.fft.rfftfreq(n, d)`: `k * (1.0 / (n * d))` for k = 0 ..= n // 2.
pub fn rfftfreq(n: usize, d: f64) -> Vec<f64> {
    let val = 1.0 / (n as f64 * d);
    (0..=n / 2).map(|k| k as f64 * val).collect()
}

/// Python's `round(x)` of a float: the nearest integer, ties to even; ValueError for NaN, OverflowError
/// for the infinities (and past i64, where Python's ints go on).
pub fn py_round(x: f64) -> fusion_config::Result<i64> {
    if x.is_nan() {
        return Err(fusion_config::PyError::new(
            "ValueError",
            "cannot convert float NaN to integer",
        ));
    }
    if x.is_infinite() {
        return Err(fusion_config::PyError::new(
            "OverflowError",
            "cannot convert float infinity to integer",
        ));
    }
    let r = x.round_ties_even();
    if r >= i64::MAX as f64 || r < i64::MIN as f64 {
        return Err(fusion_config::PyError::new(
            "OverflowError",
            "Python int too large for a 64-bit integer",
        ));
    }
    Ok(r as i64)
}

/// Python's `max(a, b)` of two floats: `b` only when `b > a` (so NaN in `a` stays, NaN in `b` doesn't win).
pub fn py_max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// Python's `min(a, b)` of two floats: `b` only when `b < a`.
pub fn py_min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// Python's `round(x, ndigits)` of a float.
pub fn py_round_to(x: f64, ndigits: usize) -> f64 {
    pycompat::round_float(x, ndigits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_interpolate_as_numpy() {
        let a = [5.0, 1.0, 3.0, 2.0, 4.0];
        assert_eq!(percentile(&a, 10.0), 1.4);
        assert_eq!(percentile(&a, 95.0), 4.8);
        assert_eq!(percentile(&[7.0], 10.0), 7.0);
        assert!(percentile(&[1.0, f64::NAN], 50.0).is_nan());
    }

    #[test]
    fn medians_take_the_middle_or_the_mean_of_two() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), 2.5);
    }

    #[test]
    fn searchsorted_finds_the_first_not_less() {
        let a = [1.0, 2.0, 2.0, 3.0];
        assert_eq!(searchsorted(&a, 2.0), 1);
        assert_eq!(searchsorted(&a, 2.5), 3);
        assert_eq!(searchsorted(&a, 9.0), 4);
    }

    #[test]
    fn rounding_is_pythons() {
        assert_eq!(py_round(2.5).ok(), Some(2));
        assert_eq!(py_round(-0.5).ok(), Some(0));
        assert_eq!(py_round(3.5).ok(), Some(4));
        assert!(py_round(f64::NAN).is_err());
        assert!(py_max(f64::NAN, 0.0).is_nan());
        assert_eq!(py_max(0.0, f64::NAN), 0.0);
    }
}
