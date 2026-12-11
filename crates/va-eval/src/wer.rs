//! Word/character error rate via Levenshtein distance.

fn levenshtein<T: PartialEq>(a: &[T], b: &[T]) -> usize {
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, x) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let cost = if x == y { 0 } else { 1 };
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

fn normalize_words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c.is_whitespace() {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .map(|s| s.to_string())
        .collect()
}

/// Word error rate in [0, ∞). Empty reference: 0 if hypothesis also
/// empty, else 1.
pub fn wer(reference: &str, hypothesis: &str) -> f64 {
    let r = normalize_words(reference);
    let h = normalize_words(hypothesis);
    if r.is_empty() {
        return if h.is_empty() { 0.0 } else { 1.0 };
    }
    levenshtein(&r, &h) as f64 / r.len() as f64
}

/// Character error rate (grapheme-naive, per Unicode scalar).
pub fn cer(reference: &str, hypothesis: &str) -> f64 {
    let r: Vec<char> = reference
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let h: Vec<char> = hypothesis
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if r.is_empty() {
        return if h.is_empty() { 0.0 } else { 1.0 };
    }
    levenshtein(&r, &h) as f64 / r.len() as f64
}

/// Corpus WER over (reference, hypothesis) pairs: total edits over
/// total reference words (the standard corpus-level metric).
pub fn corpus_wer(pairs: &[(&str, &str)]) -> f64 {
    let mut edits = 0usize;
    let mut words = 0usize;
    for (r, h) in pairs {
        let rw = normalize_words(r);
        let hw = normalize_words(h);
        edits += levenshtein(&rw, &hw);
        words += rw.len();
    }
    if words == 0 {
        return 0.0;
    }
    edits as f64 / words as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wer_exact_and_errors() {
        assert_eq!(wer("book an appointment", "book an appointment"), 0.0);
        assert!(
            (wer("book an appointment tomorrow", "book appointment tomorrow") - 0.25).abs() < 1e-9
        );
        assert!((wer("kal appointment chahiye", "kal appointment") - 1.0 / 3.0).abs() < 1e-9);
        assert_eq!(wer("", ""), 0.0);
        assert_eq!(wer("", "hello"), 1.0);
        // Punctuation/case insensitive.
        assert_eq!(wer("Book, please!", "book please"), 0.0);
    }

    #[test]
    fn cer_and_corpus() {
        assert!((cer("appointment", "appointmnt") - 1.0 / 11.0).abs() < 1e-9);
        let pairs = [("one two three", "one two three"), ("four five", "four")];
        assert!((corpus_wer(&pairs) - 1.0 / 5.0).abs() < 1e-9);
    }

    #[test]
    fn indic_text_wer() {
        assert_eq!(wer("मुझे अपॉइंटमेंट चाहिए", "मुझे अपॉइंटमेंट चाहिए"), 0.0);
        assert!(wer("నాకు అపాయింట్‌మెంట్ కావాలి", "నాకు కావాలి") > 0.0);
    }
}
