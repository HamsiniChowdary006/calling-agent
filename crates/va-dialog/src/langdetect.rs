//! Language detection: Unicode script first, code-mix keywords second.
//!
//! STT providers also report a language; this detector is the
//! cross-check for text (and the fallback when STT is unsure).
//! Romanized code-mix ("kal appointment chahiye") is detected by
//! keyword evidence per language.

use va_core::Language;

fn script_language(c: char) -> Option<Language> {
    Some(match c {
        '\u{0900}'..='\u{097F}' => Language::HiIn, // Devanagari (hi/mr share script)
        '\u{0980}'..='\u{09FF}' => Language::BnIn,
        '\u{0A00}'..='\u{0A7F}' => Language::PaIn,
        '\u{0A80}'..='\u{0AFF}' => Language::GuIn,
        '\u{0B00}'..='\u{0B7F}' => Language::OdIn,
        '\u{0B80}'..='\u{0BFF}' => Language::TaIn,
        '\u{0C00}'..='\u{0C7F}' => Language::TeIn,
        '\u{0C80}'..='\u{0CFF}' => Language::KnIn,
        '\u{0D00}'..='\u{0D7F}' => Language::MlIn,
        _ => return None,
    })
}

const HINDI_WORDS: &[&str] = &[
    "chahiye",
    "kal",
    "hai",
    "mujhe",
    "appointment chahiye",
    "baje",
    "kya",
    "nahi",
    "haan",
];
const TELUGU_WORDS: &[&str] = &[
    "kavali", "repu", "nenu", "meeru", "cheyandi", "unnaru", "ledhu",
];
const TAMIL_WORDS: &[&str] = &["venum", "naalai", "enakku", "irukku", "sollunga"];
const KANNADA_WORDS: &[&str] = &["beku", "naale", "nanage", "ide", "heli"];
const MARATHI_WORDS: &[&str] = &["pahije", "udya", "mala", "aahe"];
const BENGALI_WORDS: &[&str] = &["chai", "aami", "ache", "bolun"];
const MALAYALAM_WORDS: &[&str] = &["venam", "naale", "enikku", "undu"];

fn keyword_score(lower: &str, words: &[&str]) -> usize {
    words.iter().filter(|w| lower.contains(*w)).count()
}

/// Detection with evidence: `None` when the text carries no script
/// or keyword signal (e.g. a bare "yes"), so callers can keep the
/// session language instead of flipping to English.
pub fn detect_with_evidence(text: &str) -> Option<Language> {
    let lang = detect(text);
    if lang == Language::EnIn {
        // English only counts as evidence with actual English words.
        let lower = text.to_lowercase();
        let english_words = [
            "book",
            "appointment",
            "please",
            "want",
            "cancel",
            "what",
            "doctor",
            "tomorrow",
            "name",
            "phone",
        ];
        if english_words.iter().any(|w| lower.contains(w)) {
            Some(lang)
        } else {
            None
        }
    } else {
        Some(lang)
    }
}

pub fn detect(text: &str) -> Language {
    // Script evidence wins: count Indic-script characters.
    let mut counts: Vec<(Language, usize)> = Vec::new();
    for c in text.chars() {
        if let Some(lang) = script_language(c) {
            if let Some(entry) = counts.iter_mut().find(|(l, _)| *l == lang) {
                entry.1 += 1;
            } else {
                counts.push((lang, 1));
            }
        }
    }
    if let Some((lang, _)) = counts.into_iter().max_by_key(|(_, n)| *n) {
        // Devanagari: Marathi keywords disambiguate from Hindi.
        if lang == Language::HiIn {
            let lower = text.to_lowercase();
            if MARATHI_WORDS.iter().any(|w| lower.contains(w)) {
                return Language::MrIn;
            }
        }
        return lang;
    }
    // Romanized code-mix by keywords.
    let lower = format!(" {} ", text.to_lowercase());
    let candidates = [
        (Language::HiIn, keyword_score(&lower, HINDI_WORDS)),
        (Language::TeIn, keyword_score(&lower, TELUGU_WORDS)),
        (Language::TaIn, keyword_score(&lower, TAMIL_WORDS)),
        (Language::KnIn, keyword_score(&lower, KANNADA_WORDS)),
        (Language::MrIn, keyword_score(&lower, MARATHI_WORDS)),
        (Language::BnIn, keyword_score(&lower, BENGALI_WORDS)),
        (Language::MlIn, keyword_score(&lower, MALAYALAM_WORDS)),
    ];
    if let Some((lang, score)) = candidates.into_iter().max_by_key(|(_, s)| *s) {
        if score > 0 {
            return lang;
        }
    }
    Language::EnIn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_detection() {
        assert_eq!(detect("मुझे अपॉइंटमेंट चाहिए"), Language::HiIn);
        assert_eq!(detect("నాకు అపాయింట్‌మెంట్ కావాలి"), Language::TeIn);
        assert_eq!(detect("எனக்கு அப்பாயிண்ட்மெண்ட் வேணும்"), Language::TaIn);
        assert_eq!(detect("আমার অ্যাপয়েন্টমেন্ট চাই"), Language::BnIn);
        assert_eq!(detect("ਮੈਨੂੰ ਅਪਾਇੰਟਮੈਂਟ ਚਾਹੀਦਾ ਹੈ"), Language::PaIn);
    }

    #[test]
    fn romanized_code_mix_detection() {
        assert_eq!(detect("kal appointment chahiye"), Language::HiIn);
        assert_eq!(detect("repu appointment kavali"), Language::TeIn);
        assert_eq!(detect("naalai appointment venum"), Language::TaIn);
        assert_eq!(detect("naale appointment beku"), Language::KnIn);
        assert_eq!(detect("I want to book an appointment"), Language::EnIn);
    }
}
