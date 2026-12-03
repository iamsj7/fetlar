//! List numbers in the document's own style: roman, letters, Arabic abjad and alphabetical, Hindi digits.

pub(crate) const ABJAD: &str = "أبجدهوزحطيكلمنسعفصقرشتثخذضظغ";
pub(crate) const ALIF_BA: &str = "أبتثجحخدذرزسشصضطظعغفقكلمنهوي";

pub fn roman(mut n: i64) -> String {
    if n > 3999 {
        return n.to_string(); // beyond Roman numerals (and a file could ask for billions of 'M')
    }
    const VALS: [(i64, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for (v, s) in VALS {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    if out.is_empty() {
        "0".into()
    } else {
        out
    }
}

/// 1 -> a ... 26 -> z, 27 -> aa (Word repeats the letter).
fn letters(n: i64, alphabet: &str) -> String {
    if n <= 0 {
        return n.to_string();
    }
    let chars: Vec<char> = alphabet.chars().collect();
    let k = chars.len() as i64;
    let Some(&c) = usize::try_from((n - 1).checked_rem(k).unwrap_or(0))
        .ok()
        .and_then(|i| chars.get(i))
    else {
        return n.to_string();
    };
    std::iter::repeat_n(c, ((n - 1) / k + 1).min(1000) as usize).collect()
}

pub fn fmt_num(n: i64, fmt: &str) -> String {
    match fmt.to_lowercase().as_str() {
        "upperroman" => roman(n),
        "lowerroman" => roman(n).to_lowercase(),
        "upperletter" | "alphauc" => letters(n, "ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        "lowerletter" | "alphalc" => letters(n, "abcdefghijklmnopqrstuvwxyz"),
        "arabicabjad" => letters(n, ABJAD),
        "arabicalpha" => letters(n, ALIF_BA),
        // What Word for Windows with Arabic shows; Word for Mac (English UI) shows Devanagari digits for the
        // same format and LibreOffice shows 1 2 3 (measured), so this is the Arabic-context reading.
        "hindinumbers" | "arabicindic" | "hindiarabic" => n
            .to_string()
            .chars()
            .map(|c| {
                c.to_digit(10)
                    .and_then(|d| char::from_u32(0x0660 + d))
                    .unwrap_or(c)
            })
            .collect(),
        "decimalzero" => {
            if n < 0 {
                format!("-{:01}", -n)
            } else {
                format!("{n:02}")
            }
        }
        _ => n.to_string(),
    }
}
