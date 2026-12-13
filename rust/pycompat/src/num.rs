//! Numbers as Python writes and reads them: `repr(float)`, `int(str)`, `float(str)`, `int(float)`.

use num_bigint::BigInt;
use num_traits::{FromPrimitive, Zero};

use crate::text::{decimal_value, is_space, str_repr, strip};

/// `repr(x)` (and `str(x)`) of a float: the shortest digits that read back the same, written in
/// positional notation for exponents from -4 to 15 and in scientific notation otherwise.
pub fn float_repr(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    // Rust's `{:e}` writes the shortest round-trip digits too: d[.ddd]e[-]x.
    let sci = format!("{:e}", x.abs());
    let (mantissa, exp) = sci.split_once('e').unwrap_or((sci.as_str(), "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let sign = if x.is_sign_negative() { "-" } else { "" };
    if (-4..16).contains(&exp) {
        let point = exp + 1;
        let body = if point <= 0 {
            format!("0.{}{}", "0".repeat((-point) as usize), digits)
        } else if (point as usize) >= digits.len() {
            format!("{}{}.0", digits, "0".repeat(point as usize - digits.len()))
        } else {
            format!(
                "{}.{}",
                &digits[..point as usize],
                &digits[point as usize..]
            )
        };
        format!("{sign}{body}")
    } else {
        let head = &digits[..1];
        let tail = &digits[1..];
        let exp_sign = if exp < 0 { '-' } else { '+' };
        let frac = if tail.is_empty() {
            String::new()
        } else {
            format!(".{tail}")
        };
        format!("{sign}{head}{frac}e{exp_sign}{:02}", exp.abs())
    }
}

/// Digits of any script with `_` between them, as `int()` and `float()` take them, made ASCII.
/// None when an underscore is not between two digits.
fn ascii_digits(s: &str) -> Option<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(chars.len());
    for (i, &c) in chars.iter().enumerate() {
        if c == '_' {
            let digit = |c: Option<&char>| c.is_some_and(|&c| decimal_value(c).is_some());
            if !(i > 0 && digit(chars.get(i - 1)) && digit(chars.get(i + 1))) {
                return None;
            }
            continue;
        }
        match decimal_value(c) {
            Some(d) => out.push(char::from(b'0' + d as u8)),
            None => out.push(c),
        }
    }
    Some(out)
}

/// `int(s)` for a str, base 10.
pub fn int_from_str(s: &str) -> Result<BigInt, String> {
    let bad = || format!("invalid literal for int() with base 10: {}", str_repr(s));
    let t = strip(s);
    let (negative, body) = match t.chars().next() {
        Some('-') => (true, &t[1..]),
        Some('+') => (false, &t[1..]),
        _ => (false, t),
    };
    if body.is_empty() || !body.chars().all(|c| c == '_' || decimal_value(c).is_some()) {
        return Err(bad());
    }
    let digits = ascii_digits(body).ok_or_else(bad)?;
    let n: BigInt = digits.parse().map_err(|_| bad())?;
    Ok(if negative { -n } else { n })
}

/// `float(s)` for a str.
pub fn float_from_str(s: &str) -> Result<f64, String> {
    let bad = || format!("could not convert string to float: {}", str_repr(s));
    // Python first makes every decimal digit ASCII and every space a plain one.
    let mapped: String = s
        .chars()
        .map(|c| if is_space(c) { ' ' } else { c })
        .collect();
    let t = mapped.trim_matches(' ');
    if t.is_empty() || !t.is_char_boundary(0) {
        return Err(bad());
    }
    let lowered = t.to_ascii_lowercase();
    let (sign, rest) = match lowered.chars().next() {
        Some('-') => ("-", &lowered[1..]),
        Some('+') => ("", &lowered[1..]),
        _ => ("", lowered.as_str()),
    };
    if matches!(rest, "inf" | "infinity") {
        return Ok(if sign == "-" {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }
    if rest == "nan" {
        return Ok(f64::NAN);
    }
    let digits = ascii_digits(rest).ok_or_else(bad)?;
    let valid = {
        let b = digits.as_bytes();
        let mut i = 0;
        let int_start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        let mut has_digits = i > int_start;
        if i < b.len() && b[i] == b'.' {
            i += 1;
            let frac_start = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            has_digits |= i > frac_start;
        }
        if has_digits && i < b.len() && (b[i] == b'e' || b[i] == b'E') {
            i += 1;
            if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
                i += 1;
            }
            let exp_start = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            has_digits = i > exp_start;
        }
        has_digits && i == b.len()
    };
    if !valid {
        return Err(bad());
    }
    format!("{sign}{digits}").parse::<f64>().map_err(|_| bad())
}

/// `int(x)` for a float: towards zero.
pub fn int_from_float(x: f64) -> Result<BigInt, String> {
    if x.is_nan() {
        return Err("ValueError: cannot convert float NaN to integer".into());
    }
    if x.is_infinite() {
        return Err("OverflowError: cannot convert float infinity to integer".into());
    }
    Ok(BigInt::from_f64(x.trunc()).unwrap_or_else(BigInt::zero))
}

/// `round(x, ndigits)` of a float: to the nearest multiple of 10**-ndigits, ties to even, on the
/// float's exact value (Rust's formatting rounds that way too); NaN and the infinities stay.
pub fn round_float(x: f64, ndigits: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.ndigits$}").parse().unwrap_or(x)
}

/// `format(x, "g")`: six significant digits, trailing zeros dropped, exponent form outside 1e-4..1e6.
pub fn format_g(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if x == 0.0 {
        return if x.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    let sci = format!("{x:.5e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((sci.as_str(), "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let trim = |t: &str| -> String {
        if t.contains('.') {
            t.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            t.to_string()
        }
    };
    if (-4..6).contains(&exp) {
        trim(&format!("{x:.*}", (5 - exp) as usize))
    } else {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", trim(mantissa), exp.abs())
    }
}

/// `n / 10**scale` as Python's int / int gives it: the float nearest the exact quotient.
pub fn ratio_pow10(n: i128, scale: u32) -> f64 {
    let digits = n.unsigned_abs().to_string();
    let scale = scale as usize;
    let (int, frac) = if digits.len() > scale {
        digits.split_at(digits.len() - scale)
    } else {
        ("0", digits.as_str())
    };
    let sign = if n < 0 { "-" } else { "" };
    format!("{sign}{int}.{frac:0>scale$}")
        .parse()
        .unwrap_or(f64::NAN)
}

/// Python's `divmod(a, b)` for floats (CPython's float_divmod), `b` not zero.
pub fn float_divmod(vx: f64, wx: f64) -> (f64, f64) {
    let mut m = vx % wx;
    let mut div = (vx - m) / wx;
    if m != 0.0 {
        if (wx < 0.0) != (m < 0.0) {
            m += wx;
            div -= 1.0;
        }
    } else {
        m = 0.0f64.copysign(wx);
    }
    let floordiv = if div != 0.0 {
        let mut f = div.floor();
        if div - f > 0.5 {
            f += 1.0;
        }
        f
    } else {
        0.0f64.copysign(vx / wx)
    };
    (floordiv, m)
}

/// `float(n)` of an int, correctly rounded (infinite past the float range, where Python raises
/// OverflowError).
pub fn int_to_f64(n: &BigInt) -> f64 {
    use num_traits::ToPrimitive;
    n.to_f64()
        .unwrap_or(if n.sign() == num_bigint::Sign::Minus {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_and_g() {
        assert_eq!(round_float(0.25, 1), 0.2);
        assert_eq!(round_float(2.675, 2), 2.67);
        assert!(round_float(-0.04, 1).is_sign_negative());
        for (x, want) in [
            (999999.5, "1e+06"),
            (1234567.0, "1.23457e+06"),
            (1.234e-5, "1.234e-05"),
            (0.2, "0.2"),
            (5.0, "5"),
            (100000.0, "100000"),
            (123456.5, "123456"),
            (-0.0, "-0"),
        ] {
            assert_eq!(format_g(x), want);
        }
        assert_eq!(ratio_pow10(1_683_022_272_000_000, 6), 1683022272.0);
        assert_eq!(ratio_pow10(-5, 6), -5e-6);
        assert_eq!(ratio_pow10(253_402_300_799_999_999, 6), 253402300799.999999);
    }

    #[test]
    fn floats_as_python_writes_them() {
        for (x, want) in [
            (1.0, "1.0"),
            (0.7, "0.7"),
            (1e16, "1e+16"),
            (1e15, "1000000000000000.0"),
            (1e-5, "1e-05"),
            (0.0001, "0.0001"),
            (0.1 + 0.2, "0.30000000000000004"),
            (-0.0, "-0.0"),
            (123.456, "123.456"),
            (1.5e300, "1.5e+300"),
            (5e-324, "5e-324"),
        ] {
            assert_eq!(float_repr(x), want);
        }
    }

    #[test]
    fn int_and_float_of_text() {
        assert_eq!(int_from_str(" +4_0 ").unwrap(), BigInt::from(40));
        assert_eq!(int_from_str("٤٢").unwrap(), BigInt::from(42));
        assert!(
            int_from_str("4__0").is_err()
                && int_from_str("_4").is_err()
                && int_from_str("4.0").is_err()
        );
        assert_eq!(
            int_from_str("abc").unwrap_err(),
            "invalid literal for int() with base 10: 'abc'"
        );
        assert_eq!(float_from_str(" .5 ").unwrap(), 0.5);
        assert_eq!(float_from_str("1_000.5").unwrap(), 1000.5);
        assert_eq!(float_from_str("١.٥").unwrap(), 1.5);
        assert!(float_from_str("-Infinity").unwrap().is_infinite());
        assert!(float_from_str("0x1p3").is_err() && float_from_str("").is_err());
        assert_eq!(float_from_str("1e400").unwrap(), f64::INFINITY);
    }
}
