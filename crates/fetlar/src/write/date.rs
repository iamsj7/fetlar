//! Dates for spreadsheets: a calendar date and time, and its Excel serial number.

use crate::error::{invalid, Result};
use std::fmt;

/// A calendar date and time of day, without a time zone.
///
/// Years run from 1 to 9999. February 29, 1900 is accepted, because Excel (and Lotus 1-2-3 before it)
/// believes that day existed: in the 1900 date system it has serial number 60.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DateTime {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
    nano: u32,
}

impl DateTime {
    /// A date at midnight. Fails with [`Error::Invalid`](crate::Error::Invalid) for a day that does not
    /// exist (February 29, 1900 does count, as in Excel).
    pub fn date(year: u16, month: u8, day: u8) -> Result<Self> {
        Self::new(year, month, day, 0, 0, 0)
    }

    /// A date and time (24 hour clock). A second of 60 (leap second) is refused.
    pub fn new(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Result<Self> {
        if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
            return Err(invalid(format!(
                "Not a date: year {year}, month {month}, day {day}"
            )));
        }
        let leap1900 = year == 1900 && month == 2 && day == 29;
        if day == 0 || (day > days_in_month(year, month) && !leap1900) {
            return Err(invalid(format!(
                "Not a date: year {year}, month {month}, day {day}"
            )));
        }
        if hour > 23 || minute > 59 || second > 59 {
            return Err(invalid(format!(
                "Not a time: {hour:02}:{minute:02}:{second:02}"
            )));
        }
        Ok(DateTime {
            year,
            month,
            day,
            hour,
            minute,
            second,
            nano: 0,
        })
    }

    /// Add a fraction of a second, in milliseconds (0 to 999).
    pub fn millis(mut self, ms: u16) -> Result<Self> {
        if ms > 999 {
            return Err(invalid("Milliseconds must be 0 to 999"));
        }
        self.nano = u32::from(ms) * 1_000_000;
        Ok(self)
    }

    /// Read `YYYY-MM-DD`, optionally followed by `T` or a space and `HH:MM` or `HH:MM:SS` with optional
    /// fraction (a trailing `Z` is ignored).
    pub fn parse(s: &str) -> Result<Self> {
        let bad = || invalid(format!("Not an ISO date: \"{s}\""));
        let b = s.trim().trim_end_matches('Z').as_bytes();
        let num = |lo: usize, hi: usize| -> Option<u32> {
            let d = b.get(lo..hi)?;
            if d.iter().all(u8::is_ascii_digit) {
                Some(d.iter().fold(0, |a, &c| a * 10 + u32::from(c - b'0')))
            } else {
                None
            }
        };
        if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') {
            return Err(bad());
        }
        let (y, mo, d) = (
            num(0, 4).ok_or_else(bad)?,
            num(5, 7).ok_or_else(bad)?,
            num(8, 10).ok_or_else(bad)?,
        );
        let (mut h, mut mi, mut sec, mut ms) = (0, 0, 0, 0u32);
        if b.len() > 10 {
            if !matches!(b.get(10), Some(b'T' | b' ')) || b.get(13) != Some(&b':') {
                return Err(bad());
            }
            h = num(11, 13).ok_or_else(bad)?;
            mi = num(14, 16).ok_or_else(bad)?;
            if b.len() > 16 {
                if b.get(16) != Some(&b':') {
                    return Err(bad());
                }
                sec = num(17, 19).ok_or_else(bad)?;
                if b.len() > 19 {
                    if b.get(19) != Some(&b'.') || b.len() == 20 {
                        return Err(bad());
                    }
                    let frac = b.get(20..).unwrap_or_default();
                    if !frac.iter().all(u8::is_ascii_digit) {
                        return Err(bad());
                    }
                    for (i, c) in frac.iter().take(3).enumerate() {
                        ms += u32::from(c - b'0') * [100, 10, 1].get(i).copied().unwrap_or(0);
                    }
                }
            }
        }
        let to8 = |v: u32| u8::try_from(v).map_err(|_| bad());
        let dt = Self::new(
            u16::try_from(y).map_err(|_| bad())?,
            to8(mo)?,
            to8(d)?,
            to8(h)?,
            to8(mi)?,
            to8(sec)?,
        )?;
        dt.millis(u16::try_from(ms).map_err(|_| bad())?)
    }

    /// Whether the time of day is midnight exactly.
    pub fn is_date_only(&self) -> bool {
        self.hour == 0 && self.minute == 0 && self.second == 0 && self.nano == 0
    }

    /// ISO 8601 text: `2026-03-01`, or `2026-03-01 12:30:00` (with `.mmm` when there are milliseconds).
    pub fn to_iso(&self) -> String {
        let mut s = format!("{:04}-{:02}-{:02}", self.year, self.month, self.day);
        if !self.is_date_only() {
            s.push_str(&format!(
                " {:02}:{:02}:{:02}",
                self.hour, self.minute, self.second
            ));
            if self.nano != 0 {
                s.push_str(&format!(".{:03}", self.nano / 1_000_000));
            }
        }
        s
    }

    /// W3CDTF text for document properties: `2026-03-01T12:30:00Z`.
    pub(crate) fn w3cdtf(&self) -> String {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// The Excel serial number: days since the epoch of the date system, plus the fraction of the day.
    ///
    /// The 1900 system (`date1904` false) counts January 1, 1900 as 1 and has the non-existent February
    /// 29, 1900 as 60, so March 1, 1900 is 61. The 1904 system counts January 1, 1904 as 0. Dates before
    /// the epoch fail with [`Error::Invalid`](crate::Error::Invalid): Excel has no serial for them.
    pub fn to_serial(&self, date1904: bool) -> Result<f64> {
        let days = if self.year == 1900 && self.month == 2 && self.day == 29 {
            if date1904 {
                return Err(invalid(
                    "February 29, 1900 does not exist in the 1904 date system",
                ));
            }
            60
        } else {
            let d = days_from_civil(
                i64::from(self.year),
                i64::from(self.month),
                i64::from(self.day),
            );
            if date1904 {
                d - days_from_civil(1904, 1, 1)
            } else {
                // 1899-12-30 is day 0, which is right from 1900-03-01 on; Excel's phantom leap day shifts
                // the earlier dates down by one.
                let n = d - days_from_civil(1899, 12, 30);
                if n < 61 {
                    n - 1
                } else {
                    n
                }
            }
        };
        let min = if date1904 { 0 } else { 1 };
        if days < min {
            return Err(invalid(format!(
                "{} is before the first date Excel can show in the {} date system",
                self.to_iso(),
                if date1904 { "1904" } else { "1900" }
            )));
        }
        let secs =
            u64::from(self.hour) * 3600 + u64::from(self.minute) * 60 + u64::from(self.second);
        let frac = (secs as f64 + f64::from(self.nano) / 1e9) / 86400.0;
        Ok(days as f64 + frac)
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_iso())
    }
}

fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        2 if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 (proleptic Gregorian).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn serial(s: &str, d1904: bool) -> f64 {
        DateTime::parse(s).unwrap().to_serial(d1904).unwrap()
    }

    #[test]
    fn serials_1900() {
        assert_eq!(serial("1900-01-01", false), 1.0);
        assert_eq!(serial("1900-02-28", false), 59.0);
        assert_eq!(serial("1900-02-29", false), 60.0);
        assert_eq!(serial("1900-03-01", false), 61.0);
        assert_eq!(serial("1970-01-01", false), 25569.0);
        assert_eq!(serial("2026-03-01", false), 46082.0);
        assert_eq!(serial("9999-12-31", false), 2_958_465.0);
        assert_eq!(serial("2026-03-01 12:00:00", false), 46082.5);
        assert_eq!(serial("2026-03-01T06:00", false), 46082.25);
    }

    #[test]
    fn serials_1904() {
        assert_eq!(serial("1904-01-01", true), 0.0);
        assert_eq!(serial("1904-01-02", true), 1.0);
        assert_eq!(serial("2026-03-01", true), 46082.0 - 1462.0);
    }

    #[test]
    fn out_of_range() {
        assert!(DateTime::parse("1899-12-31")
            .unwrap()
            .to_serial(false)
            .is_err());
        assert!(DateTime::parse("1903-12-31")
            .unwrap()
            .to_serial(true)
            .is_err());
        assert!(DateTime::parse("1900-02-29")
            .unwrap()
            .to_serial(true)
            .is_err());
        assert!(DateTime::parse("2026-02-29").is_err());
        assert!(DateTime::parse("2024-02-29").is_ok());
        assert!(DateTime::parse("2026-13-01").is_err());
        assert!(DateTime::parse("2026-03-01 24:00").is_err());
        assert!(DateTime::parse("2026/03/01").is_err());
        assert!(DateTime::parse("2026-03-01 10").is_err());
    }

    #[test]
    fn iso_text() {
        assert_eq!(
            DateTime::parse("2026-03-01").unwrap().to_iso(),
            "2026-03-01"
        );
        assert_eq!(
            DateTime::parse("2026-03-01T10:20:30.5Z").unwrap().to_iso(),
            "2026-03-01 10:20:30.500"
        );
    }
}
