use crate::date::{MS_PER_DAY, MS_PER_HOUR, MS_PER_MINUTE, MS_PER_SECOND};

pub(super) struct UtcDateTime {
    pub(super) year: i32,
    pub(super) month: i32,
    pub(super) date: i32,
    pub(super) day: i32,
    pub(super) hours: i32,
    pub(super) minutes: i32,
    pub(super) seconds: i32,
    pub(super) milliseconds: i32,
}

pub(super) fn parse_iso_string(source: &str) -> Option<f64> {
    let bytes = source.as_bytes();
    let (year, cursor) = parse_iso_year(source)?;
    // Year-only form: YYYY
    if cursor == bytes.len() {
        let base_ms = days_from_civil(year, 1, 1) as f64 * super::MS_PER_DAY;
        return Some(base_ms);
    }
    if bytes.get(cursor) != Some(&b'-') {
        return None;
    }
    if bytes.len() < cursor + 3 {
        return None;
    }
    let month = parse_i32(&source[cursor + 1..cursor + 3])?;
    // The month must be in range for every form (year-month and date-only
    // included), not just the date+time path checked below.
    if !(1..=12).contains(&month) {
        return None;
    }
    // Year-month form: YYYY-MM
    if cursor + 3 == bytes.len() {
        let base_ms = days_from_civil(year, month, 1) as f64 * super::MS_PER_DAY;
        return Some(base_ms);
    }
    if bytes.get(cursor + 3) != Some(&b'-') || bytes.len() < cursor + 6 {
        return None;
    }
    let day = parse_i32(&source[cursor + 4..cursor + 6])?;
    if !(1..=31).contains(&day) {
        return None;
    }
    // Date-only form: YYYY-MM-DD (interpreted as UTC per spec)
    if cursor + 6 == bytes.len() {
        let base_ms = days_from_civil(year, month, day) as f64 * super::MS_PER_DAY;
        return Some(base_ms);
    }
    // Date + time requires 'T' separator
    if bytes.get(cursor + 6) != Some(&b'T') {
        return None;
    }
    if bytes.len() < cursor + 12 {
        return None;
    }
    let hours = parse_i32(&source[cursor + 7..cursor + 9])?;
    let minutes = parse_i32(&source[cursor + 10..cursor + 12])?;
    if bytes.get(cursor + 9) != Some(&b':') {
        return None;
    }

    let mut cursor = cursor + 12;
    let mut seconds = 0;
    let mut has_seconds = false;
    if bytes.get(cursor) == Some(&b':') {
        if bytes.len() < cursor + 3 {
            return None;
        }
        seconds = parse_i32(&source[cursor + 1..cursor + 3])?;
        cursor += 3;
        has_seconds = true;
    }
    let mut millis = 0;
    if bytes.get(cursor) == Some(&b'.') {
        if !has_seconds {
            return None;
        }
        let start = cursor + 1;
        cursor = start;
        while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
            cursor += 1;
        }
        let digits = &source[start..cursor];
        if digits.is_empty() {
            return None;
        }
        millis = parse_millis(digits);
    }
    let has_utc_marker = bytes.get(cursor) == Some(&b'Z');
    if has_utc_marker {
        if cursor + 1 != bytes.len() {
            return None;
        }
    } else if cursor != bytes.len() {
        return None;
    }
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hours)
        || !(0..=59).contains(&minutes)
        || !(0..=59).contains(&seconds)
    {
        return None;
    }

    Some(
        days_from_civil(year, month, day) as f64 * MS_PER_DAY
            + f64::from(hours) * MS_PER_HOUR
            + f64::from(minutes) * MS_PER_MINUTE
            + f64::from(seconds) * MS_PER_SECOND
            + f64::from(millis),
    )
}

const MS_PER_DAY_I64: i64 = 86_400_000;
const MS_PER_HOUR_I64: i64 = 3_600_000;
const MS_PER_MINUTE_I64: i64 = 60_000;
const MS_PER_SECOND_I64: i64 = 1_000;

const WEEKDAY_BYTES: [&[u8; 3]; 7] = [b"Sun", b"Mon", b"Tue", b"Wed", b"Thu", b"Fri", b"Sat"];
const MONTH_BYTES: [&[u8; 3]; 12] = [
    b"Jan", b"Feb", b"Mar", b"Apr", b"May", b"Jun", b"Jul", b"Aug", b"Sep", b"Oct", b"Nov", b"Dec",
];

struct AsciiBuf {
    buf: [u8; 48],
    len: usize,
}

impl AsciiBuf {
    #[inline(always)]
    fn new() -> Self {
        Self {
            buf: [0u8; 48],
            len: 0,
        }
    }

    #[inline(always)]
    fn push_byte(&mut self, b: u8) {
        self.buf[self.len] = b;
        self.len += 1;
    }

    #[inline(always)]
    fn push_bytes(&mut self, bytes: &[u8]) {
        let end = self.len + bytes.len();
        self.buf[self.len..end].copy_from_slice(bytes);
        self.len = end;
    }

    #[inline(always)]
    fn push_2(&mut self, n: u32) {
        self.push_byte(b'0' + (n / 10) as u8);
        self.push_byte(b'0' + (n % 10) as u8);
    }

    #[inline(always)]
    fn push_3(&mut self, n: u32) {
        self.push_byte(b'0' + (n / 100) as u8);
        self.push_2(n % 100);
    }

    #[inline(always)]
    fn push_4(&mut self, n: u32) {
        self.push_2(n / 100);
        self.push_2(n % 100);
    }

    #[inline(always)]
    fn push_6(&mut self, n: u32) {
        self.push_2(n / 10_000);
        self.push_4(n % 10_000);
    }

    #[cold]
    #[inline(never)]
    fn push_decimal_u32(&mut self, mut n: u32) {
        let mut tmp = [0u8; 10];
        let mut i = tmp.len();
        loop {
            i -= 1;
            tmp[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        self.push_bytes(&tmp[i..]);
    }

    #[inline(always)]
    fn push_iso_year(&mut self, year: i32) {
        if (0..=9999).contains(&year) {
            self.push_4(year as u32);
        } else {
            self.push_byte(if year < 0 { b'-' } else { b'+' });
            let abs = year.unsigned_abs();
            if abs < 1_000_000 {
                self.push_6(abs);
            } else {
                self.push_decimal_u32(abs);
            }
        }
    }

    #[inline(always)]
    fn push_local_year(&mut self, year: i32) {
        let abs = if year < 0 {
            self.push_byte(b'-');
            year.unsigned_abs()
        } else {
            year as u32
        };
        if abs < 10_000 {
            self.push_4(abs);
        } else {
            self.push_decimal_u32(abs);
        }
    }

    #[inline(always)]
    fn push_hms(&mut self, hours: i32, minutes: i32, seconds: i32) {
        self.push_2(hours as u32);
        self.push_byte(b':');
        self.push_2(minutes as u32);
        self.push_byte(b':');
        self.push_2(seconds as u32);
    }

    #[inline(always)]
    fn push_date_prefix(&mut self, day: usize, month: usize, date: i32, year: i32) {
        self.push_bytes(WEEKDAY_BYTES[day]);
        self.push_byte(b' ');
        self.push_bytes(MONTH_BYTES[month]);
        self.push_byte(b' ');
        self.push_2(date as u32);
        self.push_byte(b' ');
        self.push_local_year(year);
    }

    #[inline(always)]
    fn into_js_string(self) -> crate::JsString {
        let text = std::str::from_utf8(&self.buf[..self.len]).expect("ASCII date format");
        crate::JsString::from_utf8_str(text)
    }
}

pub(super) fn format_iso_string(millis: f64) -> crate::JsString {
    let c = utc_date_time(millis);
    let mut out = AsciiBuf::new();
    out.push_iso_year(c.year);
    out.push_byte(b'-');
    out.push_2((c.month + 1) as u32);
    out.push_byte(b'-');
    out.push_2(c.date as u32);
    out.push_byte(b'T');
    out.push_hms(c.hours, c.minutes, c.seconds);
    out.push_byte(b'.');
    out.push_3(c.milliseconds as u32);
    out.push_byte(b'Z');
    out.into_js_string()
}

pub(super) fn format_utc_string(millis: f64) -> crate::JsString {
    let c = utc_date_time(millis);
    let mut out = AsciiBuf::new();
    out.push_bytes(WEEKDAY_BYTES[c.day as usize]);
    out.push_bytes(b", ");
    out.push_2(c.date as u32);
    out.push_byte(b' ');
    out.push_bytes(MONTH_BYTES[c.month as usize]);
    out.push_byte(b' ');
    out.push_local_year(c.year);
    out.push_byte(b' ');
    out.push_hms(c.hours, c.minutes, c.seconds);
    out.push_bytes(b" GMT");
    out.into_js_string()
}

pub(super) fn format_date_string(millis: f64) -> crate::JsString {
    let days = (millis.trunc() as i64).div_euclid(MS_PER_DAY_I64);
    let (year, month, date) = civil_from_days(days);
    let day = (days + 4).rem_euclid(7) as usize;
    let mut out = AsciiBuf::new();
    out.push_date_prefix(day, (month - 1) as usize, date, year);
    out.into_js_string()
}

pub(super) fn format_time_string(millis: f64) -> crate::JsString {
    let within_day = (millis.trunc() as i64).rem_euclid(MS_PER_DAY_I64) as u32;
    let total_sec = within_day / 1_000;
    let seconds = (total_sec % 60) as i32;
    let total_min = total_sec / 60;
    let minutes = (total_min % 60) as i32;
    let hours = (total_min / 60) as i32;
    let mut out = AsciiBuf::new();
    out.push_hms(hours, minutes, seconds);
    out.push_bytes(b" GMT+0000");
    out.into_js_string()
}

pub(super) fn format_local_string(millis: f64) -> crate::JsString {
    let c = utc_date_time(millis);
    let mut out = AsciiBuf::new();
    out.push_date_prefix(c.day as usize, c.month as usize, c.date, c.year);
    out.push_byte(b' ');
    out.push_hms(c.hours, c.minutes, c.seconds);
    out.push_bytes(b" GMT+0000");
    out.into_js_string()
}

#[cold]
#[inline(never)]
pub(super) fn parse_formatted_string(source: &str) -> Option<f64> {
    parse_utc_string(source).or_else(|| parse_local_string(source))
}

#[inline(always)]
pub(super) fn utc_day_from_millis(millis: f64) -> i32 {
    let days = (millis.trunc() as i64).div_euclid(MS_PER_DAY_I64);
    (days + 4).rem_euclid(7) as i32
}

#[inline(always)]
pub(super) fn utc_civil_from_millis(millis: f64) -> (i32, i32, i32) {
    let days = (millis.trunc() as i64).div_euclid(MS_PER_DAY_I64);
    let (year, month, day) = civil_from_days(days);
    (year, month - 1, day)
}

#[inline(always)]
pub(super) fn utc_hours_from_millis(millis: f64) -> i32 {
    ((millis.trunc() as i64).rem_euclid(MS_PER_DAY_I64) / MS_PER_HOUR_I64) as i32
}

#[inline(always)]
pub(super) fn utc_minutes_from_millis(millis: f64) -> i32 {
    ((millis.trunc() as i64).rem_euclid(MS_PER_HOUR_I64) / MS_PER_MINUTE_I64) as i32
}

#[inline(always)]
pub(super) fn utc_seconds_from_millis(millis: f64) -> i32 {
    ((millis.trunc() as i64).rem_euclid(MS_PER_MINUTE_I64) / MS_PER_SECOND_I64) as i32
}

#[inline(always)]
pub(super) fn utc_milliseconds_from_millis(millis: f64) -> i32 {
    (millis.trunc() as i64).rem_euclid(MS_PER_SECOND_I64) as i32
}

pub(super) fn utc_date_time(millis: f64) -> UtcDateTime {
    let time_ms = millis.trunc() as i64;
    let days = time_ms.div_euclid(MS_PER_DAY_I64);
    let within_day = time_ms.rem_euclid(MS_PER_DAY_I64) as u32;
    let total_sec = within_day / 1_000;
    let milliseconds = (within_day % 1_000) as i32;
    let seconds = (total_sec % 60) as i32;
    let total_min = total_sec / 60;
    let minutes = (total_min % 60) as i32;
    let hours = (total_min / 60) as i32;
    let (year, month, day) = civil_from_days(days);
    UtcDateTime {
        year,
        month: month - 1,
        date: day,
        day: (days + 4).rem_euclid(7) as i32,
        hours,
        minutes,
        seconds,
        milliseconds,
    }
}

pub(super) fn days_from_civil(year: i32, month: i32, day: i32) -> i64 {
    let year = year - i32::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_prime = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    i64::from(era * 146_097 + day_of_era - 719_468)
}

fn parse_millis(digits: &str) -> i32 {
    let mut value = 0;
    let mut scale = 100;
    for digit in digits.bytes().take(3) {
        value += i32::from(digit - b'0') * scale;
        scale /= 10;
    }
    value
}

fn parse_i32(source: &str) -> Option<i32> {
    source.parse::<i32>().ok()
}

fn parse_iso_year(source: &str) -> Option<(i32, usize)> {
    let bytes = source.as_bytes();
    match bytes.first() {
        Some(b'+') | Some(b'-') => {
            if bytes.len() < 7 || !bytes[1..7].iter().all(u8::is_ascii_digit) {
                return None;
            }
            if bytes[0] == b'-' && &bytes[1..7] == b"000000" {
                return None;
            }
            Some((parse_i32(&source[0..7])?, 7))
        }
        Some(_) => {
            if bytes.len() < 4 || !bytes[0..4].iter().all(u8::is_ascii_digit) {
                return None;
            }
            Some((parse_i32(&source[0..4])?, 4))
        }
        None => None,
    }
}

fn split_exact<const N: usize>(source: &str, delim: char) -> Option<[&str; N]> {
    let mut iter = source.split(delim);
    let mut parts = [""; N];
    for slot in &mut parts {
        *slot = iter.next()?;
    }
    if iter.next().is_some() {
        return None;
    }
    Some(parts)
}

fn parse_utc_string(source: &str) -> Option<f64> {
    let [weekday, day, month, year, time, tz] = split_exact::<6>(source, ' ')?;
    if !weekday.ends_with(',') || tz != "GMT" {
        return None;
    }
    let day = parse_i32(day)?;
    let month = parse_month(month)?;
    let year = parse_i32(year)?;
    let (hours, minutes, seconds) = parse_time(time)?;
    parse_formatted_components(year, month, day, hours, minutes, seconds)
}

fn parse_local_string(source: &str) -> Option<f64> {
    let [_weekday, month, day, year, time, tz] = split_exact::<6>(source, ' ')?;
    if tz != "GMT+0000" {
        return None;
    }
    let month = parse_month(month)?;
    let day = parse_i32(day)?;
    let year = parse_i32(year)?;
    let (hours, minutes, seconds) = parse_time(time)?;
    parse_formatted_components(year, month, day, hours, minutes, seconds)
}

fn parse_formatted_components(
    year: i32,
    month: i32,
    day: i32,
    hours: i32,
    minutes: i32,
    seconds: i32,
) -> Option<f64> {
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hours)
        || !(0..=59).contains(&minutes)
        || !(0..=59).contains(&seconds)
    {
        return None;
    }
    Some(
        days_from_civil(year, month, day) as f64 * MS_PER_DAY
            + f64::from(hours) * MS_PER_HOUR
            + f64::from(minutes) * MS_PER_MINUTE
            + f64::from(seconds) * MS_PER_SECOND,
    )
}

fn parse_time(source: &str) -> Option<(i32, i32, i32)> {
    let [h, m, s] = split_exact::<3>(source, ':')?;
    Some((parse_i32(h)?, parse_i32(m)?, parse_i32(s)?))
}

fn parse_month(source: &str) -> Option<i32> {
    match source {
        "Jan" => Some(1),
        "Feb" => Some(2),
        "Mar" => Some(3),
        "Apr" => Some(4),
        "May" => Some(5),
        "Jun" => Some(6),
        "Jul" => Some(7),
        "Aug" => Some(8),
        "Sep" => Some(9),
        "Oct" => Some(10),
        "Nov" => Some(11),
        "Dec" => Some(12),
        _ => None,
    }
}

fn civil_from_days(days: i64) -> (i32, i32, i32) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era as i32 + (era as i32) * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += i32::from(month <= 2);
    (year, month as i32, day as i32)
}
