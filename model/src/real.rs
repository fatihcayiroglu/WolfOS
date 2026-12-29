//! The functions a scientific calculator has (ADR-0527), of binary fractions
//! of 64 bits, without a C library. They are good to some 14 digits, of which
//! the calculator shows 12. What has no answer is a NaN, what is too large an
//! infinity, as the machine's own arithmetic has it.

pub const PI: f64 = core::f64::consts::PI;
pub const E: f64 = core::f64::consts::E;
/// ln 2 in two parts, the first with zeros at its end.
const LN2: [f64; 2] = [6.931_471_803_691_238e-1, 1.908_214_929_270_587_7e-10];
/// A right angle in three parts, the first two with zeros at their ends.
const RIGHT: [f64; 3] = [1.570_796_310_901_641_8, 1.589_325_471_229_585_7e-8, 6.123_233_995_736_766e-17];
/// Beyond this a binary fraction does not say where in a turn it is.
const TURNS: f64 = 1e8;

/// The nearest whole number, halves away from zero.
pub fn round(x: f64) -> f64 {
    let whole = trunc(x);
    if (x - whole).abs() >= 0.5 { whole + if x < 0.0 { -1.0 } else { 1.0 } } else { whole }
}

/// Without what follows the point.
pub fn trunc(x: f64) -> f64 {
    // From here on there is nothing after the point, and i64 has room for all
    // before.
    if x.abs() < 4_503_599_627_370_496.0 { x as i64 as f64 } else { x }
}

pub fn floor(x: f64) -> f64 {
    let whole = trunc(x);
    if whole > x { whole - 1.0 } else { whole }
}

/// `x` times 2 to the power of `n`.
fn scaled(mut x: f64, mut n: i32) -> f64 {
    let two = |n: i32| f64::from_bits(((n + 1023) as u64) << 52);
    while n > 1023 {
        (x, n) = (x * two(1023), n - 1023);
    }
    while n < -1022 {
        (x, n) = (x * two(-1022), n + 1022);
    }
    x * two(n)
}

/// `x` as a number from 1 to 2 and a power of 2. For finite ones above zero.
fn parts(x: f64) -> (f64, i32) {
    if x < f64::MIN_POSITIVE {
        let (m, n) = parts(x * scaled(1.0, 100));
        return (m, n - 100);
    }
    let bits = x.to_bits();
    (f64::from_bits(bits & !(0x7ff << 52) | 1023 << 52), (bits >> 52) as i32 - 1023)
}

pub fn sqrt(x: f64) -> f64 {
    if x < 0.0 || x.is_nan() {
        return f64::NAN;
    }
    if x == 0.0 || x.is_infinite() {
        return x;
    }
    let (mut m, mut n) = parts(x);
    if n % 2 != 0 {
        (m, n) = (m * 2.0, n - 1);
    }
    // From a third of a digit to all of them in five steps.
    let mut root = 0.6 + 0.4 * m;
    for _ in 0..6 {
        root = (root + m / root) / 2.0;
    }
    scaled(root, n / 2)
}

pub fn cbrt(x: f64) -> f64 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let root = exp(ln(x.abs()) / 3.0);
    // One step of Newton's puts the last digits right.
    let root = root - (root - x.abs() / (root * root)) / 3.0;
    if x < 0.0 { -root } else { root }
}

pub fn exp(x: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    if x > 710.0 {
        return f64::INFINITY;
    }
    if x < -746.0 {
        return 0.0;
    }
    let n = round(x / core::f64::consts::LN_2);
    let r = x - n * LN2[0] - n * LN2[1];
    // Taylor's series: r is at most 0.35.
    let sum = (1..=14).rev().fold(1.0, |sum, k| 1.0 + sum * r / f64::from(k));
    scaled(sum, n as i32)
}

pub fn ln(x: f64) -> f64 {
    if x < 0.0 || x.is_nan() {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if x.is_infinite() {
        return x;
    }
    let (mut m, mut n) = parts(x);
    if m > core::f64::consts::SQRT_2 {
        (m, n) = (m / 2.0, n + 1);
    }
    let s = (m - 1.0) / (m + 1.0);
    let square = s * s;
    let sum = (0..14).rev().fold(0.0, |sum, k| sum * square + 1.0 / f64::from(2 * k + 1));
    f64::from(n) * LN2[0] + (2.0 * s * sum + f64::from(n) * LN2[1])
}

pub fn log10(x: f64) -> f64 {
    whole_power(x, 10.0).unwrap_or_else(|| ln(x) / core::f64::consts::LN_10)
}

pub fn log2(x: f64) -> f64 {
    whole_power(x, 2.0).unwrap_or_else(|| ln(x) / core::f64::consts::LN_2)
}

/// The whole number `n` for which `base` to the power of it is `x`, exactly.
fn whole_power(x: f64, base: f64) -> Option<f64> {
    if x.is_nan() || x <= 0.0 || x.is_infinite() {
        return None;
    }
    let n = round(ln(x) / ln(base));
    (powi(base, n as i32) == x).then_some(n)
}

/// By squaring: exact as long as the numbers are whole and fit.
fn powi(x: f64, n: i32) -> f64 {
    let (mut square, mut left, mut all) = (x, n.unsigned_abs(), 1.0);
    while left > 0 {
        if left & 1 != 0 {
            all *= square;
        }
        square *= square;
        left >>= 1;
    }
    if n < 0 { 1.0 / all } else { all }
}

pub fn pow(x: f64, y: f64) -> f64 {
    if y == trunc(y) && y.abs() <= 1024.0 {
        return if x == 0.0 && y < 0.0 { f64::NAN } else { powi(x, y as i32) };
    }
    if x == 0.0 {
        return if y > 0.0 { 0.0 } else { f64::NAN };
    }
    if x < 0.0 {
        // A whole power beyond the range above is even or odd by itself.
        return if y == trunc(y) { exp(y * ln(-x)) * if y / 2.0 == trunc(y / 2.0) { 1.0 } else { -1.0 } } else { f64::NAN };
    }
    exp(y * ln(x))
}

/// Which quarter of a turn `x` is nearest to, and how far it is from there.
fn quarter(x: f64) -> (i64, f64) {
    let n = round(x / core::f64::consts::FRAC_PI_2);
    (n as i64 & 3, ((x - n * RIGHT[0]) - n * RIGHT[1]) - n * RIGHT[2])
}

/// The sine and cosine of at most an eighth of a turn, by Taylor's series.
fn small(r: f64) -> (f64, f64) {
    let square = r * r;
    let series = |first: i32| (0..10).rev().fold(1.0, |sum, k| {
        let k = first + 2 * k;
        1.0 - sum * square / f64::from(k * (k + 1))
    });
    (r * series(2), series(1))
}

fn turned((n, r): (i64, f64)) -> (f64, f64) {
    let (sin, cos) = small(r);
    match n {
        0 => (sin, cos),
        1 => (cos, -sin),
        2 => (-sin, -cos),
        _ => (-cos, sin),
    }
}

/// The sine and the cosine of an angle in radians.
pub fn sin_cos(x: f64) -> (f64, f64) {
    if !x.is_finite() || x.abs() > TURNS {
        return (f64::NAN, f64::NAN);
    }
    let (sin, cos) = turned(quarter(x));
    // What is left of a number that stands for a multiple of pi, and could
    // not be it.
    let clean = |value: f64| if value.abs() < 3e-16 * x.abs().max(1.0) && x != value { 0.0 } else { value };
    (if x.abs() < 1.0 { sin } else { clean(sin) }, clean(cos))
}

/// The same of an angle in degrees, exact at each right angle.
pub fn sin_cos_degrees(x: f64) -> (f64, f64) {
    if !x.is_finite() {
        return (f64::NAN, f64::NAN);
    }
    let x = x % 360.0;
    let n = round(x / 90.0);
    let (sin, cos) = turned((n as i64 & 3, (x - n * 90.0) * (PI / 180.0)));
    // A half is a half, at 30 degrees and its like.
    let clean = |value: f64| if (value.abs() - 0.5).abs() < 2e-16 { if value < 0.0 { -0.5 } else { 0.5 } } else { value };
    (clean(sin), clean(cos))
}

pub fn atan(x: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    if x < 0.0 {
        return -atan(-x);
    }
    if x > 1.0 {
        return core::f64::consts::FRAC_PI_2 - atan(1.0 / x);
    }
    // tan 30 degrees more or less brings it below tan 15 degrees.
    const ROOT: f64 = 1.732_050_807_568_877_2;
    if x > 0.268 {
        return core::f64::consts::FRAC_PI_6 + atan((x * ROOT - 1.0) / (x + ROOT));
    }
    let square = x * x;
    x * (0..16).rev().fold(0.0, |sum, k| 1.0 / f64::from(2 * k + 1) - sum * square)
}

pub fn asin(x: f64) -> f64 {
    if x.is_nan() || x.abs() > 1.0 {
        return f64::NAN;
    }
    if x.abs() == 1.0 { x * core::f64::consts::FRAC_PI_2 } else { atan(x / sqrt((1.0 - x) * (1.0 + x))) }
}

pub fn acos(x: f64) -> f64 {
    if x.is_nan() || x.abs() > 1.0 {
        return f64::NAN;
    }
    if x == -1.0 { PI } else { 2.0 * atan(sqrt((1.0 - x) / (1.0 + x))) }
}

pub fn sinh(x: f64) -> f64 {
    if x.abs() < 0.5 {
        let square = x * x;
        return x * (1..=8).rev().fold(1.0, |sum, k| 1.0 + sum * square / f64::from(2 * k * (2 * k + 1)));
    }
    (exp(x) - exp(-x)) / 2.0
}

pub fn cosh(x: f64) -> f64 {
    (exp(x) + exp(-x)) / 2.0
}

pub fn tanh(x: f64) -> f64 {
    if x.abs() > 20.0 { if x < 0.0 { -1.0 } else { 1.0 } } else { sinh(x) / cosh(x) }
}

/// `n!`, for whole numbers from 0 on.
pub fn factorial(n: f64) -> f64 {
    if n < 0.0 || n != trunc(n) || n.is_nan() {
        return f64::NAN;
    }
    if n > 170.0 { f64::INFINITY } else { (1..=n as u32).fold(1.0, |all, k| all * f64::from(k)) }
}

/// The digits a number is shown with.
const DIGITS: usize = 12;
/// The longest that [`write`] writes: a sign, a zero and a point, five zeros,
/// the digits; or a power of ten behind them.
pub const TEXT: usize = 24;

/// Write `value` with up to 12 digits, and with a power of ten if it is very
/// large or small: 1.5e20.
pub fn write(value: f64, out: &mut [u8; TEXT]) -> &str {
    use core::fmt::Write;
    /// What is printed into a piece of memory that is large enough.
    struct Into<'a>(&'a mut [u8], usize);
    impl Write for Into<'_> {
        fn write_str(&mut self, text: &str) -> core::fmt::Result {
            let to = self.0.get_mut(self.1..self.1 + text.len()).ok_or(core::fmt::Error)?;
            to.copy_from_slice(text.as_bytes());
            self.1 += text.len();
            Ok(())
        }
    }
    if !value.is_finite() {
        return "?";
    }
    // d.ddddddddddde-n
    let mut plain = [0; 32];
    let mut into = Into(&mut plain, 0);
    let _ = write!(into, "{:.*e}", DIGITS - 1, value.abs());
    let len = into.1;
    let text = &plain[..len];
    let mark = text.iter().position(|&byte| byte == b'e').unwrap_or(text.len());
    let power = core::str::from_utf8(&text[(mark + 1).min(text.len())..]).ok().and_then(|text| text.parse::<i32>().ok()).unwrap_or(0);
    let mut digits = [b'0'; DIGITS];
    let mut count = 0;
    for &byte in text[..mark].iter().filter(|byte| byte.is_ascii_digit()) {
        digits[count] = byte;
        count += 1;
    }
    while count > 1 && digits[count - 1] == b'0' {
        count -= 1;
    }
    let digits = &digits[..count];
    let mut into = Into(out, 0);
    let mut put = |text: &[u8]| _ = into.write_str(core::str::from_utf8(text).unwrap_or("?"));
    if value < 0.0 && digits != b"0" {
        put(b"-");
    }
    let point = power + 1;
    if (1..=DIGITS as i32).contains(&point) {
        let point = point as usize;
        put(&digits[..count.min(point)]);
        (count..point).for_each(|_| put(b"0"));
        if count > point {
            put(b".");
            put(&digits[point..]);
        }
    } else if (-5..=0).contains(&point) {
        put(b"0.");
        (point..0).for_each(|_| put(b"0"));
        put(digits);
    } else {
        put(&digits[..1]);
        if count > 1 {
            put(b".");
            put(&digits[1..]);
        }
        let _ = write!(into, "e{power}");
    }
    let len = into.1;
    core::str::from_utf8(&out[..len]).unwrap_or("?")
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::String;

    fn close(name: &str, x: f64, got: f64, want: f64) {
        let off = (got - want).abs();
        assert!(got.is_nan() && want.is_nan() || got == want || off <= 2e-14 * want.abs().max(f64::MIN_POSITIVE), "{name}({x}) = {got}, want {want}");
    }

    #[test]
    fn functions_are_what_the_host_says() {
        let mut x = 1.0e-300;
        while x < 1.0e300 {
            for (name, ours, theirs) in [
                ("ln", ln as fn(f64) -> f64, f64::ln as fn(f64) -> f64), ("sqrt", sqrt, f64::sqrt), ("cbrt", cbrt, f64::cbrt),
                ("log10", log10, f64::log10), ("log2", log2, f64::log2), ("atan", atan, f64::atan), ("tanh", tanh, f64::tanh),
            ] {
                // Near 1 a logarithm is small, and only its distance counts.
                close(name, x, ours(x), theirs(x));
            }
            x *= 1.37;
        }
        for n in -7000..7000 {
            let x = f64::from(n) * 0.1013;
            close("exp", x, exp(x), x.exp());
            close("sinh", x, sinh(x), x.sinh());
            close("cosh", x, cosh(x), x.cosh());
            let ((sin, cos), (their_sin, their_cos)) = (sin_cos(x), x.sin_cos());
            assert!((sin - their_sin).abs() < 1e-15 && (cos - their_cos).abs() < 1e-15, "{x}: {sin} {cos}, want {their_sin} {their_cos}");
            let x = f64::from(n) / 7000.0;
            close("asin", x, asin(x), x.asin());
            close("acos", x, acos(x), x.acos());
            close("sinh", x, sinh(x), x.sinh());
            assert_eq!([round(x * 50.0), trunc(x * 50.0), floor(x * 50.0)], [(x * 50.0).round(), (x * 50.0).trunc(), (x * 50.0).floor()]);
            for y in [0.5, 1.7, -2.3, 3.0, -7.0, 1500.5] {
                let x = (x + 1.0001) * 3.0;
                let (got, want) = (pow(x, y), x.powf(y));
                assert!(got == want || (got - want).abs() <= 3e-13 * want.abs().max(1e-290), "{x}^{y} = {got}, want {want}");
            }
        }
        for n in [1e5, 123_456.789, 9.9e7] {
            let ((sin, cos), (a, b)) = (sin_cos(n), f64::sin_cos(n));
            assert!((sin - a).abs() < 1e-14 && (cos - b).abs() < 1e-14, "{n}");
        }
    }

    #[test]
    fn what_should_be_even_is() {
        assert_eq!([sin_cos(PI).0, sin_cos(PI / 2.0).1, sin_cos(100.0 * PI).0], [0.0; 3]);
        assert_eq!([30.0, 150.0, 210.0, 330.0, 390.0].map(|x| sin_cos_degrees(x).0), [0.5, 0.5, -0.5, -0.5, 0.5]);
        assert_eq!([0.0, 90.0, 180.0, 270.0, -90.0, 3600.0].map(sin_cos_degrees), [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0), (-1.0, 0.0), (0.0, 1.0)]);
        assert_eq!([sqrt(144.0), sqrt(2.25), cbrt(-27.0), pow(2.0, 100.0), log10(1000.0), log2(1024.0), log10(0.001)],
                   [12.0, 1.5, -3.0, 1_267_650_600_228_229_401_496_703_205_376.0, 3.0, 10.0, -3.0]);
        assert_eq!([factorial(0.0), factorial(5.0), factorial(171.0)], [1.0, 120.0, f64::INFINITY]);
        assert!([sqrt(-1.0), ln(-1.0), asin(1.1), acos(-1.1), pow(-8.0, 0.5), pow(0.0, -1.0), factorial(2.5), factorial(-1.0), sin_cos(1e9).0].iter().all(|x| x.is_nan()));
        assert_eq!([exp(1000.0), exp(-1000.0), ln(0.0)], [f64::INFINITY, 0.0, f64::NEG_INFINITY]);
        assert_eq!(pow(-1.0, 1_000_001.0), -1.0);
    }

    #[test]
    fn numbers_are_written_as_people_do() {
        for (value, want) in [
            (0.0, "0"), (-0.0, "0"), (0.1 + 0.2, "0.3"), (1.0, "1"), (-1.5, "-1.5"), (100.0, "100"), (123_456_789_012.0, "123456789012"),
            (1_234_567_890_123.0, "1.23456789012e12"), (0.000_001, "0.000001"), (0.000_000_1, "1e-7"), (-1.25e-9, "-1.25e-9"),
            (2.0 / 3.0, "0.666666666667"), (PI, "3.14159265359"), (0.999_999_999_999_9, "1"), (999_999_999_999.9, "1e12"),
            (1e300, "1e300"), (-1.234_567_890_123e-300, "-1.23456789012e-300"), (f64::NAN, "?"), (-0.000_001_234_567_890_12, "-0.00000123456789012"),
        ] {
            assert_eq!(String::from(write(value, &mut [0; TEXT])), want);
        }
    }
}
