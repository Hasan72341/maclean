use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

/// A point in time with second precision, matching the timestamps the Swift
/// backend reads from the filesystem and encodes as ISO 8601.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub secs: i64,
    pub nanos: u32,
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    ((y + if m <= 2 { 1 } else { 0 }) as i32, m as u32, d as u32)
}

fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn split_secs(secs: i64) -> (i32, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    (
        y,
        m,
        d,
        (rem / 3_600) as u32,
        ((rem % 3_600) / 60) as u32,
        (rem % 60) as u32,
    )
}

impl Date {
    pub fn now() -> Date {
        Date::from_system_time(SystemTime::now())
    }

    pub fn from_system_time(time: SystemTime) -> Date {
        match time.duration_since(UNIX_EPOCH) {
            Ok(d) => Date {
                secs: d.as_secs() as i64,
                nanos: d.subsec_nanos(),
            },
            Err(e) => {
                let d = e.duration();
                Date {
                    secs: -(d.as_secs() as i64) - if d.subsec_nanos() > 0 { 1 } else { 0 },
                    nanos: if d.subsec_nanos() > 0 {
                        1_000_000_000 - d.subsec_nanos()
                    } else {
                        0
                    },
                }
            }
        }
    }

    pub fn from_unix(secs: i64) -> Date {
        Date { secs, nanos: 0 }
    }

    pub fn adding_seconds(self, seconds: i64) -> Date {
        Date {
            secs: self.secs + seconds,
            nanos: self.nanos,
        }
    }

    pub fn adding_days(self, days: i64) -> Date {
        self.adding_seconds(days * 86_400)
    }

    pub fn seconds_since(self, other: Date) -> i64 {
        self.secs - other.secs
    }

    pub fn days_since(self, other: Date) -> i64 {
        self.seconds_since(other) / 86_400
    }

    /// `yyyy-MM-dd'T'HH:mm:ssZ`, as produced by JSONEncoder's ISO 8601 strategy.
    pub fn iso8601(self) -> String {
        let (y, m, d, hh, mm, ss) = split_secs(self.secs);
        format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, m, d, hh, mm, ss)
    }

    /// `d MMM yyyy`, the abbreviated date used by the CLI text output.
    pub fn abbreviated(self) -> String {
        let (y, m, d, _, _, _) = split_secs(self.secs);
        format!("{} {} {}", d, MONTHS[(m - 1) as usize], y)
    }

    /// `yyyy-MM-dd HH:mm:ss Z`, the format `mdls -raw` prints for dates.
    pub fn mdls_string(self) -> String {
        let (y, m, d, hh, mm, ss) = split_secs(self.secs);
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} +0000",
            y, m, d, hh, mm, ss
        )
    }

    pub fn parse_iso8601(input: &str) -> Option<Date> {
        let (date, time) = input.split_once(['T', ' '])?;
        let mut date_parts = date.split('-');
        let y: i32 = date_parts.next()?.parse().ok()?;
        let m: u32 = date_parts.next()?.parse().ok()?;
        let d: u32 = date_parts.next()?.parse().ok()?;

        let (clock, offset) = split_time_zone(time)?;
        let mut clock_parts = clock.split(':');
        let hh: u32 = clock_parts.next()?.parse().ok()?;
        let mm: u32 = clock_parts.next()?.parse().ok()?;
        let seconds_part = clock_parts.next().unwrap_or("0");
        let ss: u32 = seconds_part.split('.').next().unwrap_or("0").parse().ok()?;

        let secs =
            days_from_civil(y, m, d) * 86_400 + hh as i64 * 3_600 + mm as i64 * 60 + ss as i64
                - offset;
        Some(Date::from_unix(secs))
    }

    /// Parses `yyyy-MM-dd HH:mm:ss Z`, the value `mdls` prints.
    pub fn parse_stamp(input: &str) -> Option<Date> {
        let mut parts = input.split_whitespace();
        let date = parts.next()?;
        let clock = parts.next()?;
        let zone = parts.next()?;
        let mut date_parts = date.split('-');
        let y: i32 = date_parts.next()?.parse().ok()?;
        let m: u32 = date_parts.next()?.parse().ok()?;
        let d: u32 = date_parts.next()?.parse().ok()?;
        let mut clock_parts = clock.split(':');
        let hh: u32 = clock_parts.next()?.parse().ok()?;
        let mm: u32 = clock_parts.next()?.parse().ok()?;
        let ss: u32 = clock_parts.next()?.parse().ok()?;
        let offset = parse_offset(zone)?;
        let secs =
            days_from_civil(y, m, d) * 86_400 + hh as i64 * 3_600 + mm as i64 * 60 + ss as i64
                - offset;
        Some(Date::from_unix(secs))
    }
}

fn split_time_zone(time: &str) -> Option<(&str, i64)> {
    if let Some(clock) = time.strip_suffix('Z') {
        return Some((clock, 0));
    }
    for sign in ['+', '-'] {
        if let Some(index) = time.rfind(sign) {
            let clock = &time[..index];
            let offset = parse_offset(&time[index..])?;
            return Some((clock, offset));
        }
    }
    Some((time, 0))
}

fn parse_offset(zone: &str) -> Option<i64> {
    let sign = match zone.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let digits: String = zone[1..].chars().filter(|c| *c != ':').collect();
    if digits.len() < 4 {
        return None;
    }
    let hours: i64 = digits[..2].parse().ok()?;
    let minutes: i64 = digits[2..4].parse().ok()?;
    Some(sign * (hours * 3_600 + minutes * 60))
}

impl Serialize for Date {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.iso8601())
    }
}

struct DateVisitor;

impl Visitor<'_> for DateVisitor {
    type Value = Date;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("an ISO 8601 timestamp")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Date, E> {
        Date::parse_iso8601(value).ok_or_else(|| E::custom("invalid ISO 8601 timestamp"))
    }
}

impl<'de> Deserialize<'de> for Date {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Date, D::Error> {
        deserializer.deserialize_str(DateVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso8601_round_trip() {
        let date = Date::parse_iso8601("2023-11-14T22:13:20Z").unwrap();
        assert_eq!(date.secs, 1_700_000_000);
        assert_eq!(date.iso8601(), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn parses_offsets_and_fractions() {
        let a = Date::parse_iso8601("2023-11-15T03:43:20+05:30").unwrap();
        assert_eq!(a.secs, 1_700_000_000);
        let b = Date::parse_iso8601("2023-11-14T22:13:20.987Z").unwrap();
        assert_eq!(b.secs, 1_700_000_000);
    }

    #[test]
    fn parses_mdls_stamp() {
        let date = Date::parse_stamp("2023-11-14 22:13:20 +0000").unwrap();
        assert_eq!(date.secs, 1_700_000_000);
    }

    #[test]
    fn before_epoch() {
        let date = Date::from_unix(-1);
        assert_eq!(date.iso8601(), "1969-12-31T23:59:59Z");
    }
}
