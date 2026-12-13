//! `hash()` of the values whose hash Python doesn't randomise: ints, floats and tuples of them
//! (64-bit CPython: modulo the Mersenne prime 2**61 - 1, tuples by xxHash's lanes).

const BITS: u32 = 61;
const MODULUS: u64 = (1 << BITS) - 1;
const INF: i64 = 314_159;

fn fix(x: i64) -> i64 {
    if x == -1 { -2 } else { x }
}

/// `hash(i)` of an int.
pub fn int(i: i128) -> i64 {
    let m = (i.unsigned_abs() % u128::from(MODULUS)) as i64;
    fix(if i < 0 { -m } else { m })
}

/// `hash(v)` of a float (NaN: Python hashes the object; here 0, which no caller relies on).
pub fn float(v: f64) -> i64 {
    if v.is_infinite() {
        return if v > 0.0 { INF } else { -INF };
    }
    if v.is_nan() {
        return 0;
    }
    let (mut m, mut e) = frexp(v);
    let sign: i64 = if m < 0.0 {
        m = -m;
        -1
    } else {
        1
    };
    let mut x: u64 = 0;
    while m != 0.0 {
        x = ((x << 28) & MODULUS) | (x >> (BITS - 28));
        m *= 268_435_456.0;
        e -= 28;
        let y = m as u64;
        m -= y as f64;
        x += y;
        if x >= MODULUS {
            x -= MODULUS;
        }
    }
    let e = if e >= 0 {
        (e % BITS as i32) as u32
    } else {
        BITS - 1 - ((-1 - e) % BITS as i32) as u32
    };
    x = ((x << e) & MODULUS) | (x >> (BITS - e));
    fix((x as i64).wrapping_mul(sign))
}

/// `math.frexp(v)`: (m, e) with v = m * 2**e and 0.5 <= |m| < 1 (0 for 0).
fn frexp(v: f64) -> (f64, i32) {
    if v == 0.0 {
        return (v, 0);
    }
    let bits = v.to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i32;
    if exp == 0 {
        // subnormal: scale into the normal range first
        let (m, e) = frexp(v * 2f64.powi(64));
        return (m, e - 64);
    }
    let m = f64::from_bits((bits & !(0x7ff << 52)) | (1022 << 52));
    (m, exp - 1022)
}

/// `hash(t)` of a tuple whose items hash to `items`.
pub fn tuple(items: &[i64]) -> i64 {
    const P1: u64 = 11_400_714_785_074_694_791;
    const P2: u64 = 14_029_467_366_897_019_727;
    const P5: u64 = 2_870_177_450_012_600_261;
    let mut acc = P5;
    for &lane in items {
        acc = acc.wrapping_add((lane as u64).wrapping_mul(P2));
        acc = acc.rotate_left(31);
        acc = acc.wrapping_mul(P1);
    }
    acc = acc.wrapping_add((items.len() as u64) ^ (P5 ^ 3_527_539));
    if acc == u64::MAX {
        return 1_546_275_796;
    }
    acc as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_as_cpython() {
        // python3.11 -c "print(hash(1.5), hash(-2.25), hash(0.1), hash(1e300), hash(()), hash((1.5, 2.0)), hash(((0.5, 1.25),)))"
        assert_eq!(float(1.5), 1_152_921_504_606_846_977);
        assert_eq!(float(-2.25), -576_460_752_303_423_490);
        assert_eq!(float(0.1), 230_584_300_921_369_408);
        assert_eq!(float(2.0), 2);
        assert_eq!(int(-1), -2);
        assert_eq!(tuple(&[]), 5_740_354_900_026_072_187);
        assert_eq!(float(1e300), 1_224_995_262_755_759_164);
        assert_eq!(float(5e-324), 16_777_216);
        assert_eq!(float(-0.0), 0);
        assert_eq!(tuple(&[float(1.5), float(2.0)]), 8_274_728_468_405_361_693);
        assert_eq!(
            tuple(&[tuple(&[float(0.5), float(1.25)])]),
            8_755_598_671_763_990_941
        );
    }
}
