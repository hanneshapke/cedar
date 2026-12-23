//! Numbers written out where the model on this computer misreads the digits. It slurs a German
//! year, any German number from 1,000 on, and a clock time in German or French ("12:01 Uhr" comes
//! out as "201 Uhr"); it reads smaller numbers, decimals and the other languages well. Only those
//! forms are changed, and only for that model: a provider gets the text as it is.

use regex::{Captures, Regex};
use std::borrow::Cow;
use std::sync::LazyLock;

/// `14:30`, `14:30 Uhr`; three parts (`1:02:03`) are caught to be left alone.
static TIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\d{1,2}):(\d{2})(:\d+)?\b( Uhr\b)?").unwrap());
/// `22.12.2026`.
static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\d{1,2})\.(\d{1,2})\.(\d{4})\b").unwrap());
/// Everything digits are part of, so that a number is only read as one where it stands alone:
/// not in `B2026`, `1.2.3`, `2026-12-22` or a phone number's groups.
static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\w+]*\d(?:[\w./:\-]*\w)?(?:,\d+)?").unwrap());
static PLAIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([1-9]\d{3,5}|[1-9]\d{0,2}(?:\.\d{3})+)(?:,(\d{1,2}))?$").unwrap());

const MONTHS: [&str; 12] = [
    "Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober", "November", "Dezember",
];

/// The text as the model is given it.
pub fn write_out<'a>(text: &'a str, language: Option<&str>) -> Cow<'a, str> {
    match language {
        Some("de") => {
            let text = TIME.replace_all(text, |c: &Captures| time(c, |hour, minute| {
                let hour = if hour == 1 { "ein".into() } else { german(hour) };
                if minute == 0 { format!("{hour} Uhr") } else { format!("{hour} Uhr {}", german(minute)) }
            }));
            let text = DATE.replace_all(&text, |c: &Captures| {
                let (day, month, year) = (&c[1], c[2].parse::<usize>().unwrap_or(0), c[3].parse().unwrap_or(0));
                match MONTHS.get(month.wrapping_sub(1)) {
                    Some(month) if year >= 1000 => format!("{}. {month} {}", day.trim_start_matches('0'), german_year(year)),
                    _ => c[0].to_string(),
                }
            }).into_owned();
            Cow::Owned(NUMBER.replace_all(&text, |c: &Captures| german_number(&c[0]).unwrap_or_else(|| c[0].to_string())).into_owned())
        }
        Some("fr") => TIME.replace_all(text, |c: &Captures| time(c, |hour, minute| {
            let hours = if hour < 2 { "heure" } else { "heures" };
            if minute == 0 { format!("{hour} {hours}") } else { format!("{hour} {hours} {minute}") }
        })),
        _ => Cow::Borrowed(text),
    }
}

/// A clock time in words, or what stood there if it is none (a ratio, a duration, a score).
fn time(c: &Captures, words: impl Fn(u32, u32) -> String) -> String {
    match (c[1].parse(), c[2].parse()) {
        (Ok(hour), Ok(minute)) if c.get(3).is_none() && hour <= 24 && minute < 60 => words(hour, minute),
        _ => c[0].to_string(),
    }
}

fn german_number(written: &str) -> Option<String> {
    let c = PLAIN.captures(written)?;
    let grouped = c[1].contains('.');
    let n: u32 = c[1].replace('.', "").parse().ok().filter(|n| *n < 1_000_000)?;
    let mut words = if grouped || c.get(2).is_some() { german(n) } else { german_year(n) };
    if let Some(decimals) = c.get(2) {
        words.push_str(" Komma");
        for digit in decimals.as_str().bytes() {
            words.push(' ');
            words.push_str(&german(u32::from(digit - b'0')));
        }
    }
    Some(words)
}

/// As a year is said: 1998 is "neunzehnhundertachtundneunzig".
fn german_year(n: u32) -> String {
    match n {
        1100..=1999 if n.is_multiple_of(100) => format!("{}hundert", german(n / 100)),
        1100..=1999 => format!("{}hundert{}", german(n / 100), german(n % 100)),
        _ => german(n),
    }
}

/// A number below a million in German words.
fn german(n: u32) -> String {
    const SMALL: [&str; 20] = [
        "null", "eins", "zwei", "drei", "vier", "fünf", "sechs", "sieben", "acht", "neun", "zehn", "elf", "zwölf", "dreizehn",
        "vierzehn", "fünfzehn", "sechzehn", "siebzehn", "achtzehn", "neunzehn",
    ];
    const TENS: [&str; 10] = ["", "", "zwanzig", "dreißig", "vierzig", "fünfzig", "sechzig", "siebzig", "achtzig", "neunzig"];
    // "eins" loses its s before what it counts.
    let counting = |n: u32| {
        let words = german(n);
        if n % 100 == 1 { words[..words.len() - 1].to_string() } else { words }
    };
    let rest = |n: u32| if n == 0 { String::new() } else { german(n) };
    match n {
        0..=19 => SMALL[n as usize].into(),
        20..=99 if n.is_multiple_of(10) => TENS[n as usize / 10].into(),
        20..=99 => format!("{}und{}", counting(n % 10), TENS[n as usize / 10]),
        100..=999 => format!("{}hundert{}", counting(n / 100), rest(n % 100)),
        _ => format!("{}tausend{}", counting(n / 1000), rest(n % 1000)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn german_times_years_and_thousands() {
        for (written, said) in [
            ("Heute ist der 22. Dezember 2026 (12:01 Uhr Ortszeit).", "Heute ist der 22. Dezember zweitausendsechsundzwanzig (zwölf Uhr eins Ortszeit)."),
            ("Um 14:30, um 09:00 Uhr und um 1:05 Uhr.", "Um vierzehn Uhr dreißig, um neun Uhr und um ein Uhr fünf."),
            ("Seit 1998, nicht 1900.", "Seit neunzehnhundertachtundneunzig, nicht neunzehnhundert."),
            ("Am 03.01.2027.", "Am 3. Januar zweitausendsiebenundzwanzig."),
            ("1.250 Euro, 1.250,50 Euro, 21.101 Euro", "eintausendzweihundertfünfzig Euro, eintausendzweihundertfünfzig Komma fünf null Euro, einundzwanzigtausendeinhunderteins Euro"),
            // Read well as they are, or no such number.
            ("350 Euro, 3,5 Grad, 48 Personen", "350 Euro, 3,5 Grad, 48 Personen"),
            ("B2026, 2026-12-22, 1.2.3, 1:02:03, 16:90, 0170 555, +491234", "B2026, 2026-12-22, 1.2.3, 1:02:03, 16:90, 0170 555, +491234"),
            ("Ende 2026.", "Ende zweitausendsechsundzwanzig."),
        ] {
            assert_eq!(write_out(written, Some("de")), said);
        }
    }

    #[test]
    fn french_times_and_no_other_language() {
        assert_eq!(write_out("Le train part à 14:30, pas à 01:00, le 22 décembre 2026.", Some("fr")), "Le train part à 14 heures 30, pas à 1 heure, le 22 décembre 2026.");
        assert_eq!(write_out("At 14:30 in 2026.", Some("en")), "At 14:30 in 2026.");
        assert_eq!(write_out("12:01 2026", None), "12:01 2026");
    }
}
