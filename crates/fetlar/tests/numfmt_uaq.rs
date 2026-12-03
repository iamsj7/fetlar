//! The Umm al-Qura calendar (`[$-1170409]`) checked against Excel for Mac for every day from serial 1 to
//! 79,999: `fixtures/numfmt_uaq_month_starts.tsv` has the first day of each Hijri month Excel showed. Excel
//! follows its own month-length table between serials 121 and 47251 (1318 to 1450 AH) and the Kuwaiti
//! algorithm outside it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use fetlar::numfmt::format_number;

#[test]
fn every_day_matches_excel() {
    let starts: Vec<(i64, i64, i64)> = include_str!("fixtures/numfmt_uaq_month_starts.tsv")
        .lines()
        .map(|l| {
            let mut p = l.split('\t').map(|n| n.parse::<i64>().unwrap());
            (p.next().unwrap(), p.next().unwrap(), p.next().unwrap())
        })
        .collect();
    assert!(starts.len() > 2500);
    let mut checked = 0;
    for serial in starts[0].0..80_000i64 {
        if serial == 60 {
            assert_eq!(format_number(60.0, "[$-1170409]dd/mm/yyyy", false), "####");
            continue;
        }
        let at = starts.partition_point(|s| s.0 <= serial) - 1;
        let (first, year, month) = starts[at];
        // Excel's serials 1..=59 are a day behind the calendar (it has a 29 February 1900 as serial 60).
        let real = |n: i64| if n < 60 { n + 1 } else { n };
        let day = real(serial) - real(first) + 1;
        let expected = format!("{day:02}/{month:02}/{year}");
        let got = format_number(serial as f64, "[$-1170409]dd/mm/yyyy", false);
        assert_eq!(got, expected, "serial {serial}");
        checked += 1;
    }
    assert!(checked > 79_000);
}

#[test]
fn names_follow_the_table() {
    let f = |v: f64, code: &str| format_number(v, code, false);
    // Excel: 45231 -> 17/04/1445, 46082 -> 12/09/1447 (Kuwaiti: 13/09/1447).
    assert_eq!(f(45231.0, "[$-1170000]B2dd/mm/yyyy;@"), "17/04/1445");
    assert_eq!(f(46082.0, "[$-1170000]B2dd/mm/yyyy;@"), "12/09/1447");
    assert_eq!(f(46082.0, "B2dd/mm/yyyy"), "13/09/1447");
    assert_eq!(
        f(45231.0, "[$-1170409]d mmmm yyyy"),
        "17 Rabi\u{2bb} II 1445"
    );
    assert_eq!(
        f(45026.0, "[$-1170409]dddd d mmmm yyyy"),
        "Monday 19 Ramadan 1444"
    );
    assert_eq!(
        f(45026.0, "[$-1170401]dddd d mmmm yyyy"),
        "الإثنين 19 رمضان 1444"
    );
    assert_eq!(
        f(45026.0, "[$-1170000]dddd d mmmm yyyy"),
        "الإثنين 19 رمضان 1444"
    );
}
