//! Locale prefixes of number formats: `[$-401]`, `[$-ar-SA]`, `[$SAR-401]`, `[$-2000401]`, `[$-1060401]`.
//!
//! The hex value is `0xNNCCLLLL`: LLLL the Windows locale id, CC the calendar (6 = Hijri) and N the digit
//! system (2 = Arabic-Indic, 3 = Persian, 4 = Devanagari, ...), as Excel reads them.

/// Which names the locale uses for months, days and AM/PM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Names {
    #[default]
    English,
    /// Arabic with يناير, فبراير, ... (Saudi Arabia, Egypt, UAE, Oman, Libya, Kuwait, ...).
    Arabic,
    /// Arabic with كانون الثاني, شباط, ... (Iraq, Syria, Jordan, Lebanon).
    Levant,
}

/// `[$-F800]` and `[$-F400]`: the system long date and time, which replace the rest of the section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sys {
    Date,
    Time,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Loc {
    pub names: Names,
    /// Digit system (0 and 1: ASCII digits).
    pub digits: u8,
    pub hijri: bool,
    /// Calendar 0x17 (Umm al-Qura) rather than the Kuwaiti Hijri calendar.
    pub uaq: bool,
    pub sys: Option<Sys>,
    /// AM/PM are written in Arabic (a locale said so; the `B2` prefix alone only changes names).
    pub ampm_arabic: bool,
    /// The format code has a `[$-...]` locale of its own.
    pub explicit: bool,
}

impl Loc {
    pub fn arabic(self) -> bool {
        self.names != Names::English
    }

    /// Parses the text after `[` of a bracket such as `$-409`, `$SAR-401` or `$-ar-SA`. None: not a locale.
    pub fn parse(inner: &str) -> Option<Loc> {
        let rest = inner.strip_prefix('$')?;
        let (_, tag) = rest.split_once('-')?;
        let mut loc = Loc {
            explicit: true,
            ..Loc::default()
        };
        if tag.eq_ignore_ascii_case("x-sysdate") {
            loc.sys = Some(Sys::Date);
        } else if tag.eq_ignore_ascii_case("x-systime") {
            loc.sys = Some(Sys::Time);
        } else if !tag.is_empty() && tag.chars().all(|c| c.is_ascii_hexdigit()) {
            let v = u32::from_str_radix(tag, 16).ok()?;
            let lcid = v & 0xFFFF;
            let calendar = (v >> 16) & 0xFF;
            loc.names = names_for_lcid(lcid);
            loc.digits = ((v >> 24) & 0xF) as u8;
            loc.hijri = matches!(calendar, 6 | 0x17);
            loc.uaq = calendar == 0x17;
            loc.ampm_arabic = loc.names != Names::English;
            match lcid {
                0xF800 => loc.sys = Some(Sys::Date),
                0xF400 => loc.sys = Some(Sys::Time),
                // A Hijri calendar without a language: Arabic names, as for the `B2` prefix.
                0 if loc.hijri => loc.names = Names::Arabic,
                _ => {}
            }
        } else {
            let lower = tag.to_ascii_lowercase();
            let (lang, region) = lower.split_once('-').unwrap_or((&lower, ""));
            if lang == "ar" {
                loc.names = if matches!(region, "iq" | "sy" | "jo" | "lb") {
                    Names::Levant
                } else {
                    Names::Arabic
                };
                loc.ampm_arabic = true;
            }
        }
        Some(loc)
    }
}

fn names_for_lcid(lcid: u32) -> Names {
    if lcid & 0x3FF != 0x01 {
        return Names::English;
    }
    match lcid {
        0x0801 | 0x2801 | 0x2C01 | 0x3001 => Names::Levant,
        _ => Names::Arabic,
    }
}

const ARABIC_MONTHS: [&str; 12] = [
    "يناير",
    "فبراير",
    "مارس",
    "أبريل",
    "مايو",
    "يونيو",
    "يوليو",
    "أغسطس",
    "سبتمبر",
    "أكتوبر",
    "نوفمبر",
    "ديسمبر",
];
const LEVANT_MONTHS: [&str; 12] = [
    "كانون\u{a0}الثاني",
    "شباط",
    "آذار",
    "نيسان",
    "أيار",
    "حزيران",
    "تموز",
    "آب",
    "أيلول",
    "تشرين\u{a0}الأول",
    "تشرين\u{a0}الثاني",
    "كانون\u{a0}الأول",
];
/// Monday first.
const ARABIC_DAYS: [&str; 7] = [
    "الإثنين",
    "الثلاثاء",
    "الأربعاء",
    "الخميس",
    "الجمعة",
    "السبت",
    "الأحد",
];

pub(super) fn month_name(names: Names, month: i64) -> Option<&'static str> {
    let i = usize::try_from(month - 1).ok()?;
    match names {
        Names::English => None,
        Names::Arabic => ARABIC_MONTHS.get(i).copied(),
        Names::Levant => LEVANT_MONTHS.get(i).copied(),
    }
}

pub(super) fn day_name(names: Names, weekday: usize) -> Option<&'static str> {
    match names {
        Names::English => None,
        _ => ARABIC_DAYS.get(weekday).copied(),
    }
}

pub(super) const ARABIC_AM: &str = "ص";
pub(super) const ARABIC_PM: &str = "م";

/// Replaces ASCII digits with the digits of the digit system `sys` (2..=15); other systems unchanged.
pub(super) fn digits(s: &str, sys: u8) -> String {
    let zero: u32 = match sys {
        2 => 0x0660,
        3 => 0x06F0,
        4 => 0x0966,
        5 => 0x09E6,
        6 => 0x0A66,
        7 => 0x0AE6,
        8 => 0x0B66,
        9 => 0x0BE6, // Tamil has no zero: Excel leaves 0 alone
        10 => 0x0C66,
        11 => 0x0CE6,
        12 => 0x0D66,
        13 => 0x0E50,
        14 => 0x0ED0,
        15 => 0x0F20,
        _ => return s.to_string(),
    };
    s.chars()
        .map(|c| match c.to_digit(10) {
            Some(0) if sys == 9 => '0',
            Some(d) if c.is_ascii_digit() => char::from_u32(zero + d).unwrap_or(c),
            _ => c,
        })
        .collect()
}
