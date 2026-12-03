//! The Hijri calendars as Excel computes them.
//!
//! The default (`B2`, calendar 6) is the "Kuwaiti algorithm": a tabular calendar with months of 30 and 29 days
//! and a 30-year cycle whose leap years are 2, 5, 7, 10, 13, 15, 18, 21, 24, 26 and 29. It was checked against
//! Excel for every day from 1900-01-01 to 2118.
//!
//! Calendar 0x17 (`[$-1170000]`, "Umm al-Qura") follows Excel's own table of month lengths between serials 121
//! and 47251 (1318 to 1450 AH); outside that range Excel falls back to the Kuwaiti algorithm. The table below
//! was read out of Excel for Mac day by day (tools/numfmt-oracle/uaq_table.json) and is checked against every
//! serial from 1 to 79,999 by `tests/numfmt_uaq.rs`.
//!
//! Anchor: Excel serial 1184 (1900-04-30 + ...) is 1 Muharram 1321, the first day of a cycle.

const CYCLE_DAYS: i64 = 10_631;
const ANCHOR_SERIAL: i64 = 1184;
const ANCHOR_YEAR: i64 = 1321;

fn is_leap(year: i64) -> bool {
    matches!(
        year.rem_euclid(30),
        2 | 5 | 7 | 10 | 13 | 15 | 18 | 21 | 24 | 26 | 29
    )
}

fn year_days(year: i64) -> i64 {
    if is_leap(year) {
        355
    } else {
        354
    }
}

fn month_days(year: i64, month: i64) -> i64 {
    if month % 2 == 1 || (month == 12 && is_leap(year)) {
        30
    } else {
        29
    }
}

/// (year, month, day) of an Excel serial day number (1900 date system), None where Excel shows ####:
/// serial 60 (the 1900 leap-year bug), negative serials and anything above 2958465. Serial 0 has the date of
/// serial 1 (29/08/1317; only its weekday differs).
///
/// Excel counts serials 1..=59 one day behind the real calendar (it has a 29 February 1900), so they are
/// converted as the following day.
pub(super) fn from_serial(serial: i64, uaq: bool) -> Option<(i64, i64, i64)> {
    if !(0..=2_958_465).contains(&serial) || serial == 60 {
        return None;
    }
    let serial = serial.max(1);
    if uaq {
        if let Some(date) = umm_al_qura(serial) {
            return Some(date);
        }
    }
    let s = if serial < 60 { serial + 1 } else { serial };
    let d = s - ANCHOR_SERIAL;
    let cycle = d.div_euclid(CYCLE_DAYS);
    let mut rest = d.rem_euclid(CYCLE_DAYS);
    let mut year = ANCHOR_YEAR + 30 * cycle;
    while rest >= year_days(year) {
        rest -= year_days(year);
        year += 1;
    }
    let mut month = 1;
    while month < 12 && rest >= month_days(year, month) {
        rest -= month_days(year, month);
        month += 1;
    }
    Some((year, month, rest + 1))
}

/// First serial and first year (AH) of [`UAQ_YEARS`].
const UAQ_START: i64 = 121;
const UAQ_FIRST_YEAR: i64 = 1318;

/// Per year from 1318 AH: bit `m - 1` is set when month `m` has 30 days (29 otherwise).
const UAQ_YEARS: [u16; 133] = [
    746, 1769, 3794, 3748, 3402, 2710, 1334, 2741, 3498, 2980, 2889, 2707, 1323, 2647, 1206, 2741,
    1450, 3413, 3370, 2646, 1198, 2397, 748, 1749, 1706, 1365, 1195, 2395, 698, 1397, 2994, 1892,
    1865, 1621, 683, 1371, 2778, 1748, 3785, 3474, 3365, 2637, 685, 1389, 2922, 2898, 2725, 2635,
    1175, 2359, 694, 1397, 3434, 3410, 2710, 2349, 605, 1245, 2778, 1492, 3497, 3410, 2730, 1238,
    2486, 884, 1897, 1874, 1701, 1355, 2731, 1370, 2773, 3538, 3492, 3401, 2709, 1325, 2653, 1370,
    2773, 1706, 1685, 1323, 2647, 1198, 2422, 1388, 2901, 2730, 2645, 1197, 2397, 730, 1497, 3506,
    2980, 2890, 2645, 693, 1397, 2922, 3026, 3012, 2953, 2709, 1325, 1453, 2922, 1748, 3529, 3474,
    2726, 2390, 686, 1389, 874, 2901, 2730, 2381, 1181, 2397, 698, 1461, 1450, 3413, 2714, 2350,
    622, 1373, 2778, 1748, 1701,
];

/// (year, month, day) from Excel's Umm al-Qura table; None outside serials 121..=47251.
fn umm_al_qura(serial: i64) -> Option<(i64, i64, i64)> {
    let mut rest = serial.checked_sub(UAQ_START).filter(|r| *r >= 0)?;
    for (i, mask) in UAQ_YEARS.iter().enumerate() {
        for m in 0..12u32 {
            let len = if (mask >> m) & 1 == 1 { 30 } else { 29 };
            if rest < len {
                return Some((UAQ_FIRST_YEAR + i as i64, i64::from(m) + 1, rest + 1));
            }
            rest -= len;
        }
    }
    None
}

pub(super) const MONTHS_AR: [&str; 12] = [
    "محرم",
    "صفر",
    "ربيع\u{a0}الأول",
    "ربيع\u{a0}الثاني",
    "جمادى\u{a0}الأولى",
    "جمادى\u{a0}الثانية",
    "رجب",
    "شعبان",
    "رمضان",
    "شوال",
    "ذو\u{a0}القعدة",
    "ذو\u{a0}الحجة",
];

pub(super) const MONTHS_EN: [&str; 12] = [
    "Muharram",
    "Safar",
    "Rabi\u{2bb} I",
    "Rabi\u{2bb} II",
    "Jumada I",
    "Jumada II",
    "Rajab",
    "Sha\u{2bb}ban",
    "Ramadan",
    "Shawwal",
    "Dhu\u{2bb}l-Qi\u{2bb}dah",
    "Dhu\u{2bb}l-Hijjah",
];

/// Day names Excel prints for the Hijri calendar with an English locale (Monday first).
pub(super) const DAYS_EN: [&str; 7] = [
    "AlEthnien",
    "AthThulatha",
    "AlArbia'a",
    "AlKhamis",
    "AlJumaa",
    "AsSabt",
    "AlAhad",
];
