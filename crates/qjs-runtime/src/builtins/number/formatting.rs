pub(crate) fn number_to_js_string(number: f64) -> String {
    if number.is_nan() {
        "NaN".to_owned()
    } else if number == f64::INFINITY {
        "Infinity".to_owned()
    } else if number == f64::NEG_INFINITY {
        "-Infinity".to_owned()
    } else if number == 0.0 {
        "0".to_owned()
    } else if number.fract() == 0.0 && number.abs() < 1e15 {
        integer_to_string(number as i64)
    } else if number.abs() >= 1e21 || number.abs() < 1e-6 {
        to_js_exponential_string(number)
    } else {
        number.to_string()
    }
}

fn to_js_exponential_string(number: f64) -> String {
    let formatted = format!("{number:e}");
    let Some((mantissa, exponent)) = formatted.split_once('e') else {
        return formatted;
    };
    let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
    let exponent = if let Some(unsigned) = exponent.strip_prefix('-') {
        format!("-{}", unsigned.trim_start_matches('0'))
    } else {
        format!("+{}", exponent.trim_start_matches('0'))
    };
    format!("{mantissa}e{exponent}")
}

/// An integral number's digits, written directly rather than through the
/// shortest-round-trip float formatter, which is exact for these values but
/// several times slower.
fn integer_to_string(value: i64) -> String {
    let mut text = String::with_capacity(21);
    push_integer(&mut text, value);
    text
}

fn push_integer(out: &mut String, value: i64) {
    let mut digits = [0_u8; 20];
    let mut position = digits.len();
    let mut rest = value.unsigned_abs();
    loop {
        position -= 1;
        digits[position] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    if value < 0 {
        out.push('-');
    }
    for &digit in &digits[position..] {
        out.push(char::from(digit));
    }
}

pub(crate) fn push_number_to_builder(out: &mut crate::value::JsStringBuilder, number: f64) {
    if number.is_finite() && number != 0.0 {
        let magnitude = number.abs();
        if number.fract() == 0.0 && magnitude < 1e15 {
            push_integer_to_builder(out, number as i64);
            return;
        }
        if (1e-6..1e21).contains(&magnitude) {
            use std::fmt::Write;
            let _ = write!(out, "{number}");
            return;
        }
    }
    out.push_str(&number_to_js_string(number));
}

fn push_integer_to_builder(out: &mut crate::value::JsStringBuilder, value: i64) {
    let mut digits = [0_u8; 20];
    let mut position = digits.len();
    let mut rest = value.unsigned_abs();
    loop {
        position -= 1;
        digits[position] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    if value < 0 {
        out.push_ascii_byte(b'-');
    }
    for &digit in &digits[position..] {
        out.push_ascii_byte(digit);
    }
}

struct AsciiStackBuf {
    bytes: [u8; 64],
    len: usize,
    overflowed: bool,
}

impl AsciiStackBuf {
    #[inline]
    fn new() -> Self {
        Self {
            bytes: [0; 64],
            len: 0,
            overflowed: false,
        }
    }
}

impl std::fmt::Write for AsciiStackBuf {
    #[inline]
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let bytes = s.as_bytes();
        let Some(end) = self.len.checked_add(bytes.len()) else {
            self.overflowed = true;
            return Err(std::fmt::Error);
        };
        let Some(dst) = self.bytes.get_mut(self.len..end) else {
            self.overflowed = true;
            return Err(std::fmt::Error);
        };
        dst.copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }
}

/// Appends `number`'s ECMAScript `ToString` directly into `out` using stack
/// buffers for common finite values, avoiding a temporary heap `String`.
pub(crate) fn append_number_in_place(out: &mut crate::JsString, number: f64) {
    if number.is_nan() {
        out.append_ascii_bytes_in_place(b"NaN");
        return;
    }
    if number == 0.0 {
        out.append_ascii_bytes_in_place(b"0");
        return;
    }
    if number == f64::INFINITY {
        out.append_ascii_bytes_in_place(b"Infinity");
        return;
    }
    if number == f64::NEG_INFINITY {
        out.append_ascii_bytes_in_place(b"-Infinity");
        return;
    }
    let magnitude = number.abs();
    if number.fract() == 0.0 && magnitude < 1e15 {
        let value = number as i64;
        let mut digits = [0_u8; 21];
        let mut position = digits.len();
        let mut rest = value.unsigned_abs();
        loop {
            position -= 1;
            digits[position] = b'0' + (rest % 10) as u8;
            rest /= 10;
            if rest == 0 {
                break;
            }
        }
        if value < 0 {
            position -= 1;
            digits[position] = b'-';
        }
        out.append_ascii_bytes_in_place(&digits[position..]);
        return;
    }
    if (1e-6..1e21).contains(&magnitude) {
        use std::fmt::Write;
        let mut buf = AsciiStackBuf::new();
        if write!(&mut buf, "{number}").is_ok() && !buf.overflowed {
            out.append_ascii_bytes_in_place(&buf.bytes[..buf.len]);
            return;
        }
    }
    out.append_str_in_place(&number_to_js_string(number));
}
