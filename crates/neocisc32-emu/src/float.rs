//! Exact software IEEE-754 operations for the vector floating-point unit.

use crate::bigint::Big;

pub(crate) const VFP_IE: u32 = 0x08;
pub(crate) const VFP_ZE: u32 = 0x10;
pub(crate) const VFP_OE: u32 = 0x20;
pub(crate) const VFP_UE: u32 = 0x40;
pub(crate) const VFP_PE: u32 = 0x80;

pub(crate) const RND_NEAREST_EVEN: u32 = 0;
pub(crate) const RND_TOWARD_ZERO: u32 = 1;
pub(crate) const RND_TOWARD_POSITIVE: u32 = 2;
pub(crate) const RND_TOWARD_NEGATIVE: u32 = 3;

#[derive(Debug, Clone, Copy)]
pub(crate) struct FloatFormat {
    pub total_bits: u32,
    pub fraction_bits: u32,
    pub exponent_bits: u32,
    pub bias: i32,
    pub precision: u32,
    pub emin: i32,
    pub emax: i32,
}

pub(crate) const F32: FloatFormat = FloatFormat {
    total_bits: 32,
    fraction_bits: 23,
    exponent_bits: 8,
    bias: 127,
    precision: 24,
    emin: -126,
    emax: 127,
};

pub(crate) const F64: FloatFormat = FloatFormat {
    total_bits: 64,
    fraction_bits: 52,
    exponent_bits: 11,
    bias: 1023,
    precision: 53,
    emin: -1022,
    emax: 1023,
};

impl FloatFormat {
    const fn fraction_mask(self) -> u64 {
        (1u64 << self.fraction_bits) - 1
    }

    const fn exponent_mask(self) -> u64 {
        (1u64 << self.exponent_bits) - 1
    }

    const fn sign_mask(self) -> u64 {
        1u64 << (self.total_bits - 1)
    }
}

fn sign_bit(sign: bool, format: FloatFormat) -> u64 {
    if sign {
        format.sign_mask()
    } else {
        0
    }
}

fn zero_bits(sign: bool, format: FloatFormat) -> u64 {
    sign_bit(sign, format)
}

fn canonical_nan(format: FloatFormat) -> u64 {
    let quiet = 1u64 << (format.fraction_bits - 1);
    (format.exponent_mask() << format.fraction_bits) | quiet
}

fn infinity_bits(sign: bool, format: FloatFormat) -> u64 {
    sign_bit(sign, format) | (format.exponent_mask() << format.fraction_bits)
}

fn max_finite_bits(sign: bool, format: FloatFormat) -> u64 {
    sign_bit(sign, format)
        | ((format.exponent_mask() - 1) << format.fraction_bits)
        | format.fraction_mask()
}

fn overflow_bits(sign: bool, format: FloatFormat, rounding: u32) -> u64 {
    match rounding {
        RND_NEAREST_EVEN => infinity_bits(sign, format),
        RND_TOWARD_ZERO => max_finite_bits(sign, format),
        RND_TOWARD_POSITIVE => {
            if sign {
                max_finite_bits(sign, format)
            } else {
                infinity_bits(sign, format)
            }
        }
        RND_TOWARD_NEGATIVE => {
            if sign {
                infinity_bits(sign, format)
            } else {
                max_finite_bits(sign, format)
            }
        }
        _ => unreachable!("rounding is a two-bit field"),
    }
}

fn exponent_field(bits: u64, format: FloatFormat) -> u64 {
    (bits >> format.fraction_bits) & format.exponent_mask()
}

fn fraction_field(bits: u64, format: FloatFormat) -> u64 {
    bits & format.fraction_mask()
}

fn is_nan(bits: u64, format: FloatFormat) -> bool {
    exponent_field(bits, format) == format.exponent_mask() && fraction_field(bits, format) != 0
}

fn is_signaling_nan(bits: u64, format: FloatFormat) -> bool {
    is_nan(bits, format)
        && (fraction_field(bits, format) & (1u64 << (format.fraction_bits - 1))) == 0
}

fn is_infinity(bits: u64, format: FloatFormat) -> bool {
    exponent_field(bits, format) == format.exponent_mask() && fraction_field(bits, format) == 0
}

fn is_zero(bits: u64, format: FloatFormat) -> bool {
    exponent_field(bits, format) == 0 && fraction_field(bits, format) == 0
}

fn sign_of(bits: u64, format: FloatFormat) -> bool {
    bits & format.sign_mask() != 0
}

/// Decode a finite value as `significand * 2^exponent`.
fn unpack_finite(bits: u64, format: FloatFormat) -> (bool, Big, i32) {
    let sign = sign_of(bits, format);
    let field = exponent_field(bits, format);
    let fraction = fraction_field(bits, format);
    if field == 0 {
        (
            sign,
            Big::from_u64(fraction),
            format.emin - format.fraction_bits as i32,
        )
    } else {
        let significand = (1u64 << format.fraction_bits) | fraction;
        (
            sign,
            Big::from_u64(significand),
            field as i32 - format.bias - format.fraction_bits as i32,
        )
    }
}

fn should_increment(rounding: u32, sign: bool, guard: bool, sticky: bool, kept: u128) -> bool {
    let inexact = guard || sticky;
    match rounding {
        RND_NEAREST_EVEN => guard && (sticky || kept & 1 != 0),
        RND_TOWARD_ZERO => false,
        RND_TOWARD_POSITIVE => !sign && inexact,
        RND_TOWARD_NEGATIVE => sign && inexact,
        _ => unreachable!(),
    }
}

/// Round a finite exact value `magnitude * 2^exponent`, optionally with an
/// additional strictly positive fraction below the magnitude's lowest bit.
fn round_big(
    sign: bool,
    magnitude: &Big,
    exponent: i32,
    extra_sticky: bool,
    format: FloatFormat,
    rounding: u32,
    flags: &mut u32,
) -> u64 {
    if magnitude.is_zero() {
        return zero_bits(sign, format);
    }
    let mut exp = exponent + magnitude.bit_len() as i32 - 1;
    if exp > format.emax {
        *flags |= VFP_OE | VFP_PE;
        return overflow_bits(sign, format, rounding);
    }
    let normal = exp >= format.emin;
    let quantum = if normal {
        exp - (format.precision as i32 - 1)
    } else {
        format.emin - (format.precision as i32 - 1)
    };
    let shift = exponent - quantum;
    let (mut kept, guard, sticky_bits) = if shift >= 0 {
        (magnitude.to_u128() << shift as u32, false, false)
    } else {
        let drop = (-shift) as u32;
        (
            magnitude.shr_u128(drop),
            magnitude.get_bit(drop - 1),
            magnitude.low_bits_nonzero(drop - 1),
        )
    };
    let sticky = sticky_bits || extra_sticky;
    let inexact = guard || sticky;
    if should_increment(rounding, sign, guard, sticky, kept) {
        kept += 1;
    }

    if !normal {
        let half = 1u128 << (format.precision - 1);
        if kept >= half {
            if inexact {
                *flags |= VFP_PE;
            }
            return sign_bit(sign, format)
                | (1u64 << format.fraction_bits)
                | ((kept - half) as u64 & format.fraction_mask());
        }
        if inexact {
            *flags |= VFP_PE | VFP_UE;
        }
        return sign_bit(sign, format) | (kept as u64 & format.fraction_mask());
    }

    let over = 1u128 << format.precision;
    if kept == over {
        kept >>= 1;
        exp += 1;
    }
    if exp > format.emax {
        *flags |= VFP_OE | VFP_PE;
        return overflow_bits(sign, format, rounding);
    }
    if inexact {
        *flags |= VFP_PE;
    }
    let encoded_exponent = (exp + format.bias) as u64;
    sign_bit(sign, format)
        | (encoded_exponent << format.fraction_bits)
        | (kept as u64 & format.fraction_mask())
}

#[allow(clippy::too_many_arguments)]
fn finite_add(
    sign_a: bool,
    magnitude_a: &Big,
    exponent_a: i32,
    sign_b: bool,
    magnitude_b: &Big,
    exponent_b: i32,
    format: FloatFormat,
    rounding: u32,
    flags: &mut u32,
) -> u64 {
    if magnitude_a.is_zero() && magnitude_b.is_zero() {
        let zero_sign = if sign_a == sign_b {
            sign_a
        } else {
            rounding == RND_TOWARD_NEGATIVE
        };
        return zero_bits(zero_sign, format);
    }
    if magnitude_a.is_zero() {
        return round_big(
            sign_b,
            magnitude_b,
            exponent_b,
            false,
            format,
            rounding,
            flags,
        );
    }
    if magnitude_b.is_zero() {
        return round_big(
            sign_a,
            magnitude_a,
            exponent_a,
            false,
            format,
            rounding,
            flags,
        );
    }
    let common = exponent_a.min(exponent_b);
    let mut left = magnitude_a.clone();
    left.shl_bits((exponent_a - common) as u32);
    let mut right = magnitude_b.clone();
    right.shl_bits((exponent_b - common) as u32);
    if sign_a == sign_b {
        left.add_assign(&right);
        round_big(sign_a, &left, common, false, format, rounding, flags)
    } else {
        match left.cmp(&right) {
            core::cmp::Ordering::Greater => {
                left.sub_assign(&right);
                round_big(sign_a, &left, common, false, format, rounding, flags)
            }
            core::cmp::Ordering::Less => {
                right.sub_assign(&left);
                round_big(sign_b, &right, common, false, format, rounding, flags)
            }
            core::cmp::Ordering::Equal => zero_bits(rounding == RND_TOWARD_NEGATIVE, format),
        }
    }
}

fn nan_result(operands: &[u64], format: FloatFormat, flags: &mut u32) -> Option<u64> {
    if operands.iter().any(|bits| is_nan(*bits, format)) {
        if operands.iter().any(|bits| is_signaling_nan(*bits, format)) {
            *flags |= VFP_IE;
        }
        Some(canonical_nan(format))
    } else {
        None
    }
}

pub(crate) fn add(a: u64, b: u64, format: FloatFormat, rounding: u32, flags: &mut u32) -> u64 {
    if let Some(value) = nan_result(&[a, b], format, flags) {
        return value;
    }
    let sign_a = sign_of(a, format);
    let sign_b = sign_of(b, format);
    let inf_a = is_infinity(a, format);
    let inf_b = is_infinity(b, format);
    if inf_a || inf_b {
        if inf_a && inf_b && sign_a != sign_b {
            *flags |= VFP_IE;
            return canonical_nan(format);
        }
        return infinity_bits(if inf_a { sign_a } else { sign_b }, format);
    }
    let (_, magnitude_a, exponent_a) = unpack_finite(a, format);
    let (_, magnitude_b, exponent_b) = unpack_finite(b, format);
    finite_add(
        sign_a,
        &magnitude_a,
        exponent_a,
        sign_b,
        &magnitude_b,
        exponent_b,
        format,
        rounding,
        flags,
    )
}

pub(crate) fn sub(a: u64, b: u64, format: FloatFormat, rounding: u32, flags: &mut u32) -> u64 {
    let flipped = b ^ format.sign_mask();
    add(a, flipped, format, rounding, flags)
}

pub(crate) fn mul(a: u64, b: u64, format: FloatFormat, rounding: u32, flags: &mut u32) -> u64 {
    if let Some(value) = nan_result(&[a, b], format, flags) {
        return value;
    }
    let sign_a = sign_of(a, format);
    let sign_b = sign_of(b, format);
    let sign = sign_a != sign_b;
    let zero_a = is_zero(a, format);
    let zero_b = is_zero(b, format);
    let inf_a = is_infinity(a, format);
    let inf_b = is_infinity(b, format);
    if (zero_a && inf_b) || (inf_a && zero_b) {
        *flags |= VFP_IE;
        return canonical_nan(format);
    }
    if inf_a || inf_b {
        return infinity_bits(sign, format);
    }
    if zero_a || zero_b {
        return zero_bits(sign, format);
    }
    let (_, magnitude_a, exponent_a) = unpack_finite(a, format);
    let (_, magnitude_b, exponent_b) = unpack_finite(b, format);
    let product = magnitude_a.multiply(&magnitude_b);
    round_big(
        sign,
        &product,
        exponent_a + exponent_b,
        false,
        format,
        rounding,
        flags,
    )
}

fn isqrt_u128(value: u128) -> u128 {
    if value == 0 {
        return 0;
    }
    let mut low = 0u128;
    let mut high = 1u128 << 64;
    while low + 1 < high {
        let middle = (low + high) / 2;
        if middle * middle <= value {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

pub(crate) fn div(a: u64, b: u64, format: FloatFormat, rounding: u32, flags: &mut u32) -> u64 {
    if let Some(value) = nan_result(&[a, b], format, flags) {
        return value;
    }
    let sign = sign_of(a, format) != sign_of(b, format);
    let zero_a = is_zero(a, format);
    let zero_b = is_zero(b, format);
    let inf_a = is_infinity(a, format);
    let inf_b = is_infinity(b, format);
    if (zero_a && zero_b) || (inf_a && inf_b) {
        *flags |= VFP_IE;
        return canonical_nan(format);
    }
    if inf_a {
        return infinity_bits(sign, format);
    }
    if inf_b {
        return zero_bits(sign, format);
    }
    if zero_b {
        *flags |= VFP_ZE;
        return infinity_bits(sign, format);
    }
    if zero_a {
        return zero_bits(sign, format);
    }
    let (_, magnitude_a, exponent_a) = unpack_finite(a, format);
    let (_, magnitude_b, exponent_b) = unpack_finite(b, format);
    let left = magnitude_a.to_u128();
    let right = magnitude_b.to_u128();
    let precision = format.precision as i32;
    let left_bits = 128 - left.leading_zeros() as i32;
    let right_bits = 128 - right.leading_zeros() as i32;
    let shift = precision + 2 - (left_bits - right_bits);
    debug_assert!(shift >= 0);
    let numerator = left << shift as u32;
    let quotient = numerator / right;
    let remainder = numerator % right;
    let exponent = exponent_a - exponent_b - shift;
    round_big(
        sign,
        &Big::from_u128(quotient),
        exponent,
        remainder != 0,
        format,
        rounding,
        flags,
    )
}

pub(crate) fn sqrt(a: u64, format: FloatFormat, rounding: u32, flags: &mut u32) -> u64 {
    if is_nan(a, format) {
        if is_signaling_nan(a, format) {
            *flags |= VFP_IE;
        }
        return canonical_nan(format);
    }
    if is_zero(a, format) {
        return zero_bits(sign_of(a, format), format);
    }
    if sign_of(a, format) {
        *flags |= VFP_IE;
        return canonical_nan(format);
    }
    if is_infinity(a, format) {
        return infinity_bits(false, format);
    }
    let (_, mut magnitude, mut exponent) = unpack_finite(a, format);
    if exponent & 1 != 0 {
        magnitude.shl_bits(1);
        exponent -= 1;
    }
    let bits = magnitude.bit_len();
    if bits < format.precision {
        let mut shift = format.precision - bits;
        if shift & 1 != 0 {
            shift += 1;
        }
        magnitude.shl_bits(shift);
        exponent -= shift as i32;
    }
    let half_floor = (magnitude.bit_len() - 1) / 2;
    let k = format.precision + 2 - half_floor;
    let radicand = magnitude.to_u128() << (2 * k);
    let root = isqrt_u128(radicand);
    let remainder = radicand - root * root;
    round_big(
        false,
        &Big::from_u128(root),
        exponent / 2 - k as i32,
        remainder != 0,
        format,
        rounding,
        flags,
    )
}

pub(crate) fn fma(
    a: u64,
    b: u64,
    c: u64,
    format: FloatFormat,
    rounding: u32,
    flags: &mut u32,
) -> u64 {
    let any_nan = is_nan(a, format) || is_nan(b, format) || is_nan(c, format);
    let invalid_product = (is_zero(a, format) && is_infinity(b, format))
        || (is_infinity(a, format) && is_zero(b, format));
    if any_nan {
        if is_signaling_nan(a, format)
            || is_signaling_nan(b, format)
            || is_signaling_nan(c, format)
            || (invalid_product && !is_nan(c, format))
        {
            *flags |= VFP_IE;
        }
        return canonical_nan(format);
    }
    if invalid_product {
        *flags |= VFP_IE;
        return canonical_nan(format);
    }
    let sign_a = sign_of(a, format);
    let sign_b = sign_of(b, format);
    let sign_c = sign_of(c, format);
    let product_sign = sign_a != sign_b;
    let inf_a = is_infinity(a, format);
    let inf_b = is_infinity(b, format);
    let inf_c = is_infinity(c, format);
    if inf_a || inf_b {
        if inf_c && sign_c != product_sign {
            *flags |= VFP_IE;
            return canonical_nan(format);
        }
        return infinity_bits(product_sign, format);
    }
    if inf_c {
        return infinity_bits(sign_c, format);
    }
    let (_, magnitude_a, exponent_a) = unpack_finite(a, format);
    let (_, magnitude_b, exponent_b) = unpack_finite(b, format);
    let (_, magnitude_c, exponent_c) = unpack_finite(c, format);
    let product = magnitude_a.multiply(&magnitude_b);
    finite_add(
        product_sign,
        &product,
        exponent_a + exponent_b,
        sign_c,
        &magnitude_c,
        exponent_c,
        format,
        rounding,
        flags,
    )
}

fn numeric_less(a: u64, b: u64, format: FloatFormat) -> bool {
    match format.total_bits {
        32 => {
            let left = f32::from_bits(a as u32);
            let right = f32::from_bits(b as u32);
            left < right
        }
        _ => {
            let left = f64::from_bits(a);
            let right = f64::from_bits(b);
            left < right
        }
    }
}

fn numeric_equal(a: u64, b: u64, format: FloatFormat) -> bool {
    match format.total_bits {
        32 => f32::from_bits(a as u32) == f32::from_bits(b as u32),
        _ => f64::from_bits(a) == f64::from_bits(b),
    }
}

pub(crate) fn minimum_maximum(
    a: u64,
    b: u64,
    format: FloatFormat,
    maximum: bool,
    flags: &mut u32,
) -> u64 {
    let a_nan = is_nan(a, format);
    let b_nan = is_nan(b, format);
    if a_nan || b_nan {
        if is_signaling_nan(a, format) || is_signaling_nan(b, format) {
            *flags |= VFP_IE;
        }
        if a_nan && b_nan {
            return canonical_nan(format);
        }
        return if a_nan { b } else { a };
    }
    if is_zero(a, format) && is_zero(b, format) {
        let sign_a = sign_of(a, format);
        let sign_b = sign_of(b, format);
        let sign = if maximum {
            sign_a && sign_b
        } else {
            sign_a || sign_b
        };
        return zero_bits(sign, format);
    }
    if numeric_equal(a, b, format) {
        return a;
    }
    let a_less = numeric_less(a, b, format);
    if (a_less && !maximum) || (!a_less && maximum) {
        a
    } else {
        b
    }
}

pub(crate) fn compare(a: u64, b: u64, format: FloatFormat, predicate: u8, flags: &mut u32) -> bool {
    let unordered = is_nan(a, format) || is_nan(b, format);
    if is_signaling_nan(a, format) || is_signaling_nan(b, format) {
        *flags |= VFP_IE;
    }
    if unordered {
        return matches!(predicate, 1 | 6);
    }
    let (equal, less, greater) = match format.total_bits {
        32 => {
            let left = f32::from_bits(a as u32);
            let right = f32::from_bits(b as u32);
            (left == right, left < right, left > right)
        }
        _ => {
            let left = f64::from_bits(a);
            let right = f64::from_bits(b);
            (left == right, left < right, left > right)
        }
    };
    match predicate {
        0 => equal,
        1 => !equal,
        2 => less,
        3 => less || equal,
        4 => greater,
        5 => greater || equal,
        6 => false,
        7 => true,
        _ => false,
    }
}

pub(crate) fn convert_float(
    bits: u64,
    source_format: FloatFormat,
    destination_format: FloatFormat,
    rounding: u32,
    flags: &mut u32,
) -> u64 {
    if is_nan(bits, source_format) {
        if is_signaling_nan(bits, source_format) {
            *flags |= VFP_IE;
        }
        return canonical_nan(destination_format);
    }
    if is_infinity(bits, source_format) {
        return infinity_bits(sign_of(bits, source_format), destination_format);
    }
    if is_zero(bits, source_format) {
        return zero_bits(sign_of(bits, source_format), destination_format);
    }
    let (sign, magnitude, exponent) = unpack_finite(bits, source_format);
    round_big(
        sign,
        &magnitude,
        exponent,
        false,
        destination_format,
        rounding,
        flags,
    )
}

pub(crate) fn integer_to_float(
    raw: u64,
    integer_bits: u32,
    signed: bool,
    format: FloatFormat,
    rounding: u32,
    flags: &mut u32,
) -> u64 {
    let mask = if integer_bits == 64 {
        u64::MAX
    } else {
        (1u64 << integer_bits) - 1
    };
    let raw = raw & mask;
    let sign = signed && raw & (1u64 << (integer_bits - 1)) != 0;
    let magnitude = if sign {
        (raw.wrapping_neg()) & mask
    } else {
        raw
    };
    let value = Big::from_u64(magnitude);
    round_big(sign, &value, 0, false, format, rounding, flags)
}

/// Round a finite value to an integer according to the active rounding mode.
/// Returns `None` when the rounded magnitude exceeds `limit`.
fn rounded_integer(
    sign: bool,
    magnitude: &Big,
    exponent: i32,
    rounding: u32,
    limit: u128,
) -> Option<(u128, bool)> {
    if exponent >= 0 {
        let mut value = magnitude.clone();
        value.shl_bits(exponent as u32);
        if value.bit_len() > 128 {
            return None;
        }
        let integer = value.to_u128();
        if integer > limit {
            return None;
        }
        Some((integer, false))
    } else {
        let drop = (-exponent) as u32;
        let kept = magnitude.shr_u128(drop);
        let guard = magnitude.get_bit(drop - 1);
        let sticky = magnitude.low_bits_nonzero(drop - 1);
        let mut rounded = kept;
        if should_increment(rounding, sign, guard, sticky, kept) {
            rounded += 1;
        }
        if rounded > limit {
            return None;
        }
        Some((rounded, guard || sticky))
    }
}

pub(crate) fn float_to_integer(
    bits: u64,
    format: FloatFormat,
    destination_bits: u32,
    destination_signed: bool,
    rounding: u32,
    flags: &mut u32,
) -> u64 {
    if is_nan(bits, format) || is_infinity(bits, format) {
        *flags |= VFP_IE;
        return 0;
    }
    if is_zero(bits, format) {
        return 0;
    }
    let (sign, magnitude, exponent) = unpack_finite(bits, format);
    let limit = match (destination_signed, destination_bits) {
        (true, 64) => 1u128 << 63,
        (true, bits) => 1u128 << (bits - 1),
        (false, 64) => u64::MAX as u128,
        (false, bits) => (1u128 << bits) - 1,
    };
    let Some((magnitude_rounded, inexact)) =
        rounded_integer(sign, &magnitude, exponent, rounding, limit)
    else {
        *flags |= VFP_IE;
        return 0;
    };
    if magnitude_rounded == 0 {
        if inexact {
            *flags |= VFP_PE;
        }
        return 0;
    }
    if destination_signed {
        let maximum_negative = 1u128 << (destination_bits - 1);
        let maximum_positive = maximum_negative - 1;
        if (sign && magnitude_rounded > maximum_negative)
            || (!sign && magnitude_rounded > maximum_positive)
        {
            *flags |= VFP_IE;
            return 0;
        }
    } else if sign || magnitude_rounded > limit {
        *flags |= VFP_IE;
        return 0;
    }
    if inexact {
        *flags |= VFP_PE;
    }
    let mask = if destination_bits == 64 {
        u64::MAX
    } else {
        (1u64 << destination_bits) - 1
    };
    if sign {
        (0u64.wrapping_sub(magnitude_rounded as u64)) & mask
    } else {
        (magnitude_rounded as u64) & mask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addition_respects_directed_rounding_and_signed_zero() {
        let mut flags = 0;
        assert_eq!(
            add(0x3F80_0000, 0x3380_0000, F32, RND_NEAREST_EVEN, &mut flags),
            0x3F80_0000
        );
        flags = 0;
        assert_eq!(
            add(
                0x3F80_0000,
                0x3380_0000,
                F32,
                RND_TOWARD_POSITIVE,
                &mut flags
            ),
            0x3F80_0001
        );
        assert_ne!(flags & VFP_PE, 0);
        flags = 0;
        assert_eq!(
            add(
                0x0000_0000,
                0x8000_0000,
                F32,
                RND_TOWARD_POSITIVE,
                &mut flags
            ),
            0x0000_0000
        );
        assert_eq!(
            add(
                0x0000_0000,
                0x8000_0000,
                F32,
                RND_TOWARD_NEGATIVE,
                &mut flags
            ),
            0x8000_0000
        );
    }

    #[test]
    fn float_multiplication_and_division_have_ieee_special_cases() {
        let mut flags = 0;
        assert_eq!(
            mul(0x7F80_0000, 0x0000_0000, F32, RND_NEAREST_EVEN, &mut flags),
            0x7FC0_0000
        );
        assert_ne!(flags & VFP_IE, 0);
        flags = 0;
        assert_eq!(
            div(0x3F80_0000, 0x0000_0000, F32, RND_NEAREST_EVEN, &mut flags),
            0x7F80_0000
        );
        assert_ne!(flags & VFP_ZE, 0);
        flags = 0;
        assert_eq!(
            div(0x4040_0000, 0x4040_0000, F32, RND_NEAREST_EVEN, &mut flags),
            0x3F80_0000
        );
        assert_eq!(flags, 0);
    }

    #[test]
    fn sqrt_and_fma_produce_expected_bits() {
        let mut flags = 0;
        assert_eq!(
            sqrt(0x4080_0000, F32, RND_NEAREST_EVEN, &mut flags),
            0x4000_0000
        );
        assert_eq!(flags, 0);
        flags = 0;
        assert_eq!(
            fma(
                0x3F80_0001,
                0x3F80_0001,
                0xBF80_0001,
                F32,
                RND_NEAREST_EVEN,
                &mut flags
            ),
            0x3400_0001
        );
    }

    #[test]
    fn conversions_round_and_set_flags() {
        let mut flags = 0;
        assert_eq!(
            float_to_integer(0x3FC0_0000, F32, 32, true, RND_TOWARD_ZERO, &mut flags),
            1
        );
        assert_ne!(flags & VFP_PE, 0);
        flags = 0;
        assert_eq!(
            float_to_integer(0x4F00_0000, F32, 32, true, RND_NEAREST_EVEN, &mut flags),
            0
        );
        assert_ne!(flags & VFP_IE, 0);
        flags = 0;
        assert_eq!(
            integer_to_float(0xFFFF_FFFF, 32, false, F32, RND_NEAREST_EVEN, &mut flags),
            0x4F80_0000
        );
    }

    fn same_f32_reference(actual: u64, expected: f32) -> bool {
        let expected = expected.to_bits() as u64;
        (actual == expected)
            || (f32::from_bits(actual as u32).is_nan() && expected_bits_nan32(expected))
    }

    fn expected_bits_nan32(bits: u64) -> bool {
        bits & 0x7F80_0000 == 0x7F80_0000 && bits & 0x007F_FFFF != 0
    }

    fn same_f64_reference(actual: u64, expected: f64) -> bool {
        let expected = expected.to_bits();
        (actual == expected) || (f64::from_bits(actual).is_nan() && expected_bits_nan64(expected))
    }

    fn expected_bits_nan64(bits: u64) -> bool {
        bits & 0x7FF0_0000_0000_0000 == 0x7FF0_0000_0000_0000 && bits & 0x000F_FFFF_FFFF_FFFF != 0
    }

    #[test]
    fn round_to_nearest_matches_host_reference_for_random_finite_values() {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut flags = 0u32;
        for _ in 0..800 {
            let a_bits = (next() as u32) & 0x7FFF_FFFF;
            let b_bits = (next() as u32) & 0x7FFF_FFFF;
            let c_bits = (next() as u32) & 0x7FFF_FFFF;
            if (a_bits & 0x7F80_0000 == 0x7F80_0000)
                || (b_bits & 0x7F80_0000 == 0x7F80_0000)
                || (c_bits & 0x7F80_0000 == 0x7F80_0000)
            {
                continue;
            }
            let a = f32::from_bits(a_bits);
            let b = f32::from_bits(b_bits);
            let c = f32::from_bits(c_bits);
            let a64 = u64::from(a_bits);
            let b64 = u64::from(b_bits);
            let c64 = u64::from(c_bits);
            let cases = [
                (
                    add(a64, b64, F32, RND_NEAREST_EVEN, &mut flags),
                    a + b,
                    "add",
                ),
                (
                    sub(a64, b64, F32, RND_NEAREST_EVEN, &mut flags),
                    a - b,
                    "sub",
                ),
                (
                    mul(a64, b64, F32, RND_NEAREST_EVEN, &mut flags),
                    a * b,
                    "mul",
                ),
                (
                    div(a64, b64, F32, RND_NEAREST_EVEN, &mut flags),
                    a / b,
                    "div",
                ),
                (
                    sqrt(a64, F32, RND_NEAREST_EVEN, &mut flags),
                    a.sqrt(),
                    "sqrt",
                ),
                (
                    fma(a64, b64, c64, F32, RND_NEAREST_EVEN, &mut flags),
                    a.mul_add(b, c),
                    "fma",
                ),
            ];
            for (actual, expected, operation) in cases {
                assert!(
                    same_f32_reference(actual, expected),
                    "{operation} mismatch: a={a_bits:08X} b={b_bits:08X} c={c_bits:08X} actual={actual} expected={}",
                    expected.to_bits()
                );
            }
        }
        for _ in 0..250 {
            let a_bits = next() & 0x7FFF_FFFF_FFFF_FFFF;
            let b_bits = next() & 0x7FFF_FFFF_FFFF_FFFF;
            let c_bits = next() & 0x7FFF_FFFF_FFFF_FFFF;
            if (a_bits & 0x7FF0_0000_0000_0000 == 0x7FF0_0000_0000_0000)
                || (b_bits & 0x7FF0_0000_0000_0000 == 0x7FF0_0000_0000_0000)
                || (c_bits & 0x7FF0_0000_0000_0000 == 0x7FF0_0000_0000_0000)
            {
                continue;
            }
            let a = f64::from_bits(a_bits);
            let b = f64::from_bits(b_bits);
            let c = f64::from_bits(c_bits);
            let cases = [
                (
                    add(a_bits, b_bits, F64, RND_NEAREST_EVEN, &mut flags),
                    a + b,
                    "add",
                ),
                (
                    sub(a_bits, b_bits, F64, RND_NEAREST_EVEN, &mut flags),
                    a - b,
                    "sub",
                ),
                (
                    mul(a_bits, b_bits, F64, RND_NEAREST_EVEN, &mut flags),
                    a * b,
                    "mul",
                ),
                (
                    div(a_bits, b_bits, F64, RND_NEAREST_EVEN, &mut flags),
                    a / b,
                    "div",
                ),
                (
                    sqrt(a_bits, F64, RND_NEAREST_EVEN, &mut flags),
                    a.sqrt(),
                    "sqrt",
                ),
                (
                    fma(a_bits, b_bits, c_bits, F64, RND_NEAREST_EVEN, &mut flags),
                    a.mul_add(b, c),
                    "fma",
                ),
            ];
            for (actual, expected, operation) in cases {
                assert!(
                    same_f64_reference(actual, expected),
                    "{operation} mismatch: a={a_bits:016X} b={b_bits:016X} c={c_bits:016X} actual={actual:016X} expected={:016X}",
                    expected.to_bits()
                );
            }
        }
    }

    #[test]
    fn round_to_nearest_special_values_match_host_reference() {
        let f32_patterns = [
            0x0000_0000u32,
            0x8000_0000,
            0x3F80_0000,
            0xBF80_0000,
            0x0000_0001,
            0x007F_FFFF,
            0x0080_0000,
            0x7F7F_FFFF,
            0xFF7F_FFFF,
            0x7F80_0000,
            0xFF80_0000,
            0x7FC0_0000,
            0x7F80_0001,
        ];
        let mut flags = 0u32;
        for a in f32_patterns {
            for b in f32_patterns {
                let fa = f32::from_bits(a);
                let fb = f32::from_bits(b);
                let cases = [
                    (
                        add(
                            u64::from(a),
                            u64::from(b),
                            F32,
                            RND_NEAREST_EVEN,
                            &mut flags,
                        ),
                        fa + fb,
                        "add",
                    ),
                    (
                        sub(
                            u64::from(a),
                            u64::from(b),
                            F32,
                            RND_NEAREST_EVEN,
                            &mut flags,
                        ),
                        fa - fb,
                        "sub",
                    ),
                    (
                        mul(
                            u64::from(a),
                            u64::from(b),
                            F32,
                            RND_NEAREST_EVEN,
                            &mut flags,
                        ),
                        fa * fb,
                        "mul",
                    ),
                    (
                        div(
                            u64::from(a),
                            u64::from(b),
                            F32,
                            RND_NEAREST_EVEN,
                            &mut flags,
                        ),
                        fa / fb,
                        "div",
                    ),
                    (
                        fma(
                            u64::from(a),
                            u64::from(b),
                            u64::from(a),
                            F32,
                            RND_NEAREST_EVEN,
                            &mut flags,
                        ),
                        fa.mul_add(fb, fa),
                        "fma",
                    ),
                ];
                for (actual, expected, operation) in cases {
                    assert!(
                        same_f32_reference(actual, expected),
                        "{operation} special mismatch: a={a:08X} b={b:08X} actual={actual} expected={}",
                        expected.to_bits()
                    );
                }
            }
            assert!(same_f32_reference(
                sqrt(u64::from(a), F32, RND_NEAREST_EVEN, &mut flags),
                f32::from_bits(a).sqrt()
            ));
        }

        let f64_patterns = [
            0x0000_0000_0000_0000u64,
            0x8000_0000_0000_0000,
            0x3FF0_0000_0000_0000,
            0xBFF0_0000_0000_0000,
            0x0000_0000_0000_0001,
            0x000F_FFFF_FFFF_FFFF,
            0x0010_0000_0000_0000,
            0x7FEF_FFFF_FFFF_FFFF,
            0xFFEF_FFFF_FFFF_FFFF,
            0x7FF0_0000_0000_0000,
            0xFFF0_0000_0000_0000,
            0x7FF8_0000_0000_0000,
            0x7FF0_0000_0000_0001,
        ];
        for a in f64_patterns {
            for b in f64_patterns {
                let fa = f64::from_bits(a);
                let fb = f64::from_bits(b);
                let cases = [
                    (add(a, b, F64, RND_NEAREST_EVEN, &mut flags), fa + fb, "add"),
                    (sub(a, b, F64, RND_NEAREST_EVEN, &mut flags), fa - fb, "sub"),
                    (mul(a, b, F64, RND_NEAREST_EVEN, &mut flags), fa * fb, "mul"),
                    (div(a, b, F64, RND_NEAREST_EVEN, &mut flags), fa / fb, "div"),
                    (
                        fma(a, b, a, F64, RND_NEAREST_EVEN, &mut flags),
                        fa.mul_add(fb, fa),
                        "fma",
                    ),
                ];
                for (actual, expected, operation) in cases {
                    assert!(
                        same_f64_reference(actual, expected),
                        "{operation} special mismatch: a={a:016X} b={b:016X} actual={actual:016X} expected={:016X}",
                        expected.to_bits()
                    );
                }
            }
            assert!(same_f64_reference(
                sqrt(a, F64, RND_NEAREST_EVEN, &mut flags),
                f64::from_bits(a).sqrt()
            ));
        }
    }
}
