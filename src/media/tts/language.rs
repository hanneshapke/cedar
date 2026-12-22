//! What language a text is in, for the model on this computer, which reads numbers and letters by
//! the language it is told. An answer read aloud can be in another language than the page around
//! it, and is often one sentence: `whatlang` knows all the model's languages but is unsure of a
//! short text, `whichlang` knows 16 and is made for one.

use cedar_voice::release::TTS_LANGUAGES;

/// The two-letter code of the text's language, if the model speaks it.
pub fn detect(text: &str) -> Option<&'static str> {
    let code = match whatlang::detect(text) {
        None => return None,
        Some(info) if info.is_reliable() => two_letters(info.lang().code()),
        Some(_) => two_letters(whichlang::detect_language(text).three_letter_code()),
    }?;
    TTS_LANGUAGES.into_iter().find(|known| *known == code)
}

fn two_letters(code: &str) -> Option<&'static str> {
    Some(match code {
        "ara" => "ar", "bul" => "bg", "ces" => "cs", "dan" => "da", "deu" => "de", "ell" => "el",
        "eng" => "en", "spa" => "es", "est" => "et", "fin" => "fi", "fra" => "fr", "hin" => "hi",
        "hrv" => "hr", "hun" => "hu", "ind" => "id", "ita" => "it", "jpn" => "ja", "kor" => "ko",
        "lit" => "lt", "lav" => "lv", "nld" => "nl", "pol" => "pl", "por" => "pt", "ron" => "ro",
        "rus" => "ru", "slk" => "sk", "slv" => "sl", "swe" => "sv", "tur" => "tr", "ukr" => "uk",
        "vie" => "vi",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sentence_is_enough() {
        for (text, language) in [
            ("Heute ist Dienstag, der 22. Dezember 2026 (12:01 Uhr Ortszeit).", Some("de")),
            ("Today is Tuesday, December 22, 2026.", Some("en")),
            ("Il est 9 h 15.", Some("fr")),
            ("Hoy es martes, 22 de diciembre de 2026.", Some("es")),
            ("Σήμερα είναι Τρίτη.", Some("el")),
            ("Dziś jest wtorek, 22 grudnia 2026 roku, a jutro będzie padać deszcz w Warszawie.", Some("pl")),
            // Not one of the model's languages, and no language at all.
            ("今天是星期二，明天会下雨。", None),
            ("12:01", None),
        ] {
            assert_eq!(detect(text), language, "{text}");
        }
    }
}
