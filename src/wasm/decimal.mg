fn decimal_init(mut a: [i64], n: i64) {
    a[0] = 1
    a[1] = n % 1000000000
    if n >= 1000000000 {
        a[0] = 2
        a[2] = n / 1000000000
    }
}

fn decimal_scale(mut a: [i64], multiplier: i64) {
    let mut carry = 0
    let mut i = 1
    while i <= a[0] {
        let n = a[i] * multiplier + carry
        a[i] = n % 1000000000
        carry = n / 1000000000
        i = i + 1
    }
    if carry != 0 {
        a[i] = carry
        a[0] = i
    }
}

fn decimal_shift(mut a: [i64], bits: i64) {
    let mut left = bits
    while left >= 29 {
        decimal_scale(a, 536870912)
        left = left - 29
    }
    let mut scale = 1
    for i in range(left) {
        scale = scale * 2
    }
    decimal_scale(a, scale)
}

fn decimal_compare(a: [i64], b: [i64]) -> i64 {
    if a[0] != b[0] {
        return a[0] - b[0]
    }
    let mut i = a[0]
    while i > 0 {
        if a[i] != b[i] {
            return a[i] - b[i]
        }
        i = i - 1
    }
    return 0
}

fn decimal_subtract(mut a: [i64], b: [i64]) {
    let mut borrow = 0
    let mut i = 1
    while i <= b[0] or borrow != 0 {
        let mut v = a[i] - borrow
        if i <= b[0] {
            v = v - b[i]
        }
        borrow = 0
        if v < 0 {
            v = v + 1000000000
            borrow = 1
        }
        a[i] = v
        i = i + 1
    }
    while a[0] > 1 and a[a[0]] == 0 {
        a[0] = a[0] - 1
    }
}

fn decimal_write(b: i64, digits: [i64], count: i64, point: i64, precision: i64) {
    if point <= 0 {
        append_byte(b, 48)
    }
    let mut i = 0
    while i < point {
        if i < count {
            append_byte(b, 48 + digits[i])
        } else {
            append_byte(b, 48)
        }
        i = i + 1
    }
    let mut places = precision
    if precision < 0 {
        places = max(0, count - point)
    }
    if places > 0 {
        append_byte(b, 46)
        for j in range(places) {
            let k = point + j
            if k < 0 or k >= count {
                append_byte(b, 48)
            } else {
                append_byte(b, 48 + digits[k])
            }
        }
    }
}

fn decimal_finite(b: i64, significand: i64, exponent: i64, asymmetric: bool, precision: i64) {
    arena {
        let mut digits = arena.slice(336, 0)
        if significand == 0 {
            decimal_write(b, digits, 1, 1, precision)
            return
        }
        let mut numerator = arena.slice(44, 0)
        let mut denominator = arena.slice(44, 0)
        let mut lower = arena.slice(44, 0)
        let mut upper = arena.slice(44, 0)
        let mut distance = arena.slice(44, 0)
        decimal_init(numerator, significand * 4)
        decimal_init(denominator, 4)
        decimal_init(lower, 2)
        if asymmetric {
            decimal_init(lower, 1)
        }
        decimal_init(upper, 2)
        if exponent > 0 {
            decimal_shift(numerator, exponent)
            decimal_shift(lower, exponent)
            decimal_shift(upper, exponent)
        } else {
            decimal_shift(denominator, -exponent)
        }
        let mut point = 1
        while decimal_compare(numerator, denominator) >= 0 {
            decimal_scale(denominator, 10)
            point = point + 1
        }
        while decimal_compare(numerator, denominator) < 0 {
            decimal_scale(numerator, 10)
            decimal_scale(lower, 10)
            decimal_scale(upper, 10)
            point = point - 1
        }
        if precision >= 0 and point + precision <= 0 {
            decimal_scale(denominator, 5)
            if point + precision == 0 and decimal_compare(numerator, denominator) > 0 {
                digits[0] = 1
                decimal_write(b, digits, 1, 1 - precision, precision)
            } else {
                decimal_write(b, digits, 1, 1, precision)
            }
            return
        }
        let even = significand % 2 == 0
        let mut count = 0
        let mut round_up = false
        while true {
            let mut digit = 0
            while decimal_compare(numerator, denominator) >= 0 {
                decimal_subtract(numerator, denominator)
                digit = digit + 1
            }
            digits[count] = digit
            count = count + 1
            for i in range(denominator[0] + 1) {
                distance[i] = denominator[i]
            }
            decimal_subtract(distance, numerator)
            if precision < 0 {
                let lo = decimal_compare(numerator, lower)
                let hi = decimal_compare(distance, upper)
                let down = lo < 0 or lo == 0 and even
                let up = hi < 0 or hi == 0 and even
                if up or down {
                    round_up = up and (not down or decimal_compare(numerator, distance) >= 0)
                    break
                }
                decimal_scale(lower, 10)
                decimal_scale(upper, 10)
            } else {
                if count >= point + precision {
                    let halfway = decimal_compare(numerator, distance)
                    round_up = halfway > 0 or halfway == 0 and digit % 2 != 0
                    break
                }
                if numerator[0] == 1 and numerator[1] == 0 {
                    break
                }
            }
            decimal_scale(numerator, 10)
        }
        if round_up {
            while count > 0 and digits[count - 1] == 9 {
                count = count - 1
            }
            if count == 0 {
                digits[0] = 1
                count = 1
                point = point + 1
            } else {
                digits[count - 1] = digits[count - 1] + 1
            }
        }
        decimal_write(b, digits, count, point, precision)
    }
}

fn decimal_number(b: i64, negative: bool, bits: i64, unit: i64, bias: i64, fraction_bits: i64, precision: i64) {
    let exponent = bits / unit
    let fraction = bits % unit
    let special = exponent == bias * 2 + 1
    if special and fraction != 0 {
        append_text(b, raw_text("NaN"))
        return
    }
    if negative {
        append_byte(b, 45)
    }
    if special {
        append_text(b, raw_text("inf"))
        return
    }
    let mut significand = fraction
    if exponent > 0 {
        significand = significand + unit
    }
    decimal_finite(b, significand, max(1, exponent) - bias - fraction_bits, fraction == 0 and exponent > 1, precision)
}

fn append_f32(b: i64, value: f32) {
    let bits = bits32(value)
    decimal_number(b, bits >= 2147483648, bits % 2147483648, 8388608, 127, 23, -1)
}

fn decimal_f64(b: i64, value: f64, precision: i64) {
    let bits = bits64(value)
    let mut magnitude = bits
    if bits < 0 {
        magnitude = bits - -9223372036854775808
    }
    decimal_number(b, bits < 0, magnitude, 4503599627370496, 1023, 52, precision)
}

fn append_f64(b: i64, value: f64) {
    decimal_f64(b, value, -1)
}

fn format_fixed(value: f64, precision: i64) -> i64 {
    let b = buffer(32)
    decimal_f64(b, value, max(0, min(20, precision)))
    return snapshot(b)
}
