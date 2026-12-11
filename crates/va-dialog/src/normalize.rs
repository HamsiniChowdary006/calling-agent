//! Spoken-form normalization: digits, dates, times, slot extraction.
//!
//! Callers speak phone numbers digit-by-digit ("nine eight seven…",
//! "nau aath saat…"), dates relatively ("tomorrow", "kal", "repu"),
//! and times loosely ("ten thirty", "shaam paanch baje"). The dialog
//! layer normalizes all of that deterministically before tools run —
//! the LLM never has to guess a digit.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Slots {
    pub doctor_id: Option<String>,
    pub date: Option<String>,
    pub slot: Option<String>,
    pub name: Option<String>,
    pub phone_last4: Option<String>,
    pub reference: Option<String>,
    pub confirm: bool,
    pub cancel: bool,
}

fn digit_word(word: &str) -> Option<char> {
    Some(match word {
        // English
        "zero" | "oh" => '0',
        "one" => '1',
        "two" => '2',
        "three" => '3',
        "four" => '4',
        "five" => '5',
        "six" => '6',
        "seven" => '7',
        "eight" => '8',
        "nine" => '9',
        // Hindi (romanized + Devanagari)
        "shunya" | "शून्य" => '0',
        "ek" | "एक" => '1',
        "do" | "दो" => '2',
        "teen" | "तीन" => '3',
        "chaar" | "char" | "चार" => '4',
        "paanch" | "पांच" => '5',
        "chhah" | "chhe" | "छह" => '6',
        "saat" | "सात" => '7',
        "aath" | "आठ" => '8',
        "nau" | "नौ" => '9',
        // Telugu (romanized)
        "sunna" => '0',
        "okati" => '1',
        "rendu" => '2',
        "moodu" => '3',
        "naalugu" => '4',
        "aidu" => '5',
        "aaru" => '6',
        "edu" => '7',
        "enimidi" => '8',
        "tommidi" => '9',
        // Tamil (romanized)
        "onnu" => '1',
        "rendu_ta" => '2',
        "moonru" => '3',
        "naangu" => '4',
        "anju" => '5',
        "aaru_ta" => '6',
        "ezhu" => '7',
        "ettu" => '8',
        "onbadhu" => '9',
        _ => return None,
    })
}

/// Extract a digit string from mixed spoken/typed forms: sequences of
/// digit words and digit characters, ignoring other words only when
/// they separate digit groups of a phone-like run.
pub fn extract_digits(text: &str) -> String {
    let mut digits = String::new();
    for token in text.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
        if token.is_empty() {
            continue;
        }
        if token.chars().all(|c| c.is_ascii_digit()) {
            digits.push_str(token);
        } else if let Some(d) = digit_word(token) {
            digits.push(d);
        }
    }
    digits
}

pub fn phone_last4(text: &str) -> Option<String> {
    let digits = extract_digits(text);
    if digits.len() >= 4 {
        Some(digits[digits.len() - 4..].to_string())
    } else {
        None
    }
}

const MONTHS: [(&str, u32); 12] = [
    ("january", 1),
    ("february", 2),
    ("march", 3),
    ("april", 4),
    ("may", 5),
    ("june", 6),
    ("july", 7),
    ("august", 8),
    ("september", 9),
    ("october", 10),
    ("november", 11),
    ("december", 12),
];

/// Parse a date relative to `today` (YYYY-MM-DD). Handles ISO,
/// "15 december", "december 15", "tomorrow/kal/repu/naalai",
/// "day after tomorrow/parson", weekday names (next occurrence).
pub fn parse_date(text: &str, today: &str) -> Option<String> {
    let lower = text.to_lowercase();
    // ISO passthrough
    for token in lower.split(|c: char| !c.is_alphanumeric() && c != '-') {
        let parts: Vec<&str> = token.split('-').collect();
        if parts.len() == 3 && parts[0].len() == 4 {
            if let (Ok(y), Ok(m), Ok(d)) = (
                parts[0].parse::<i32>(),
                parts[1].parse::<u32>(),
                parts[2].parse::<u32>(),
            ) {
                return Some(format!("{y:04}-{m:02}-{d:02}"));
            }
        }
    }
    let (ty, tm, td) = parse_iso(today)?;
    let today_days = days_from_civil(ty, tm, td);
    if ["day after tomorrow", "parson", "ellundi"]
        .iter()
        .any(|k| lower.contains(k))
    {
        return Some(iso_from_days(today_days + 2));
    }
    if ["tomorrow", "kal", "repu", "naalai", "naale"]
        .iter()
        .any(|k| lower.split_whitespace().any(|w| w == *k))
    {
        return Some(iso_from_days(today_days + 1));
    }
    if lower.contains("today") || lower.contains("aaj") || lower.contains("ee roju") {
        return Some(today.to_string());
    }
    // "15 december" / "december 15"
    for (name, month) in MONTHS {
        if lower.contains(name) {
            let day = extract_digits(&lower.replace(name, " "))
                .chars()
                .take(2)
                .collect::<String>()
                .parse::<u32>()
                .ok()?;
            let year = if (month, day) < (tm, td) { ty + 1 } else { ty };
            return Some(format!("{year:04}-{month:02}-{day:02}"));
        }
    }
    // Weekday names: next occurrence (strictly after today).
    let weekdays = [
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ];
    for (i, name) in weekdays.iter().enumerate() {
        if lower.contains(name) {
            let today_wd = weekday_of_days(today_days); // 0=Mon
            let mut delta = (i as i64 - today_wd).rem_euclid(7);
            if delta == 0 {
                delta = 7;
            }
            return Some(iso_from_days(today_days + delta));
        }
    }
    None
}

fn parse_iso(s: &str) -> Option<(i32, u32, u32)> {
    let p: Vec<&str> = s.split('-').collect();
    Some((p[0].parse().ok()?, p[1].parse().ok()?, p[2].parse().ok()?))
}

/// Howard Hinnant's days-from-civil.
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((m + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn iso_from_days(z: i64) -> String {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

fn weekday_of_days(days: i64) -> i64 {
    // 1970-01-01 was Thursday. 0=Mon..6=Sun.
    (days + 3).rem_euclid(7)
}

/// Parse a time into "HH:MM" 24h. Handles "10:30", "ten thirty",
/// "5 pm", "shaam paanch baje" (evening five). Digit runs of 4+ are
/// treated as phone numbers and excluded, so a spoken phone number
/// can never be mistaken for a time.
pub fn parse_time(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let evening = ["pm", "shaam", "evening", "saayantram", "maalai"]
        .iter()
        .any(|k| lower.contains(k));
    for token in lower.split_whitespace() {
        if let Some((h, m)) = token.split_once(':') {
            if let (Ok(mut hh), Ok(mm)) = (h.parse::<u32>(), m.parse::<u32>()) {
                if evening && hh < 12 {
                    hh += 12;
                }
                if hh < 24 && mm < 60 {
                    return Some(format!("{hh:02}:{mm:02}"));
                }
            }
        }
    }
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    let is_digit_token = |tok: &str| -> bool {
        tok.chars().all(|c| c.is_ascii_digit()) || digit_word(tok).is_some()
    };
    // Mark tokens inside digit runs of length >= 4 (phone numbers).
    let mut in_phone_run = vec![false; tokens.len()];
    let mut run_start: Option<usize> = None;
    for i in 0..=tokens.len() {
        let digit = i < tokens.len() && is_digit_token(tokens[i]);
        if digit && run_start.is_none() {
            run_start = Some(i);
        }
        if !digit {
            if let Some(s) = run_start.take() {
                if i - s >= 4 {
                    for slot in in_phone_run.iter_mut().take(i).skip(s) {
                        *slot = true;
                    }
                }
            }
        }
    }
    let hour_word = |tok: &str| -> Option<u32> {
        match tok {
            "ten" => Some(10),
            "eleven" => Some(11),
            "twelve" => Some(12),
            _ => tok
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=12).contains(n))
                .or_else(|| {
                    digit_word(tok)
                        .and_then(|d| d.to_digit(10))
                        .filter(|n| *n >= 1)
                }),
        }
    };
    let minute_word = |tok: &str| -> Option<u32> {
        match tok {
            "thirty" | "tees" => Some(30),
            "fifteen" => Some(15),
            "forty" => Some(40),
            "zero" | "oh" => Some(0),
            _ => tok.parse::<u32>().ok().filter(|n| *n < 60),
        }
    };
    for i in 0..tokens.len() {
        if in_phone_run[i] {
            continue;
        }
        let Some(mut hour) = hour_word(tokens[i]) else {
            continue;
        };
        // Minute: following token (skipping phone-run tokens never counts).
        let mut minute = 0u32;
        let mut has_minute = false;
        if i + 1 < tokens.len() && !in_phone_run[i + 1] {
            if let Some(m) = minute_word(tokens[i + 1]) {
                // "forty five" -> 45
                if tokens[i + 1] == "forty" && i + 2 < tokens.len() && tokens[i + 2] == "five" {
                    minute = 45;
                } else {
                    minute = m;
                }
                has_minute = true;
            }
        }
        let next = tokens.get(i + 1).copied().unwrap_or("");
        let time_context = has_minute
            || evening
            || ["baje", "o'clock", "oclock", "am", "morning", "subah"].contains(&next)
            || hour >= 10;
        if !time_context {
            continue;
        }
        if evening && hour < 12 {
            hour += 12;
        }
        if hour < 24 && minute < 60 {
            return Some(format!("{hour:02}:{minute:02}"));
        }
    }
    None
}

/// Deterministic slot extraction used by FakeLlm and as a
/// post-LLM sanity layer. Doctor matching is driven by the clinic
/// config's doctor list (id + surname token) — nothing is assumed
/// about which doctors exist. `today` is injected for testability.
/// Remove ISO dates (YYYY-MM-DD) so their digits are never mistaken
/// for a time ("12:14") or a phone number.
pub fn remove_iso_dates(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        let is_iso = i + 10 <= bytes.len()
            && bytes[i..i + 4].iter().all(|b| b.is_ascii_digit())
            && bytes[i + 4] == b'-'
            && bytes[i + 5..i + 7].iter().all(|b| b.is_ascii_digit())
            && bytes[i + 7] == b'-'
            && bytes[i + 8..i + 10].iter().all(|b| b.is_ascii_digit());
        if is_iso {
            out.push(' ');
            i += 10;
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

pub fn extract_slots_with_today(text: &str, today: &str, doctors: &[(String, String)]) -> Slots {
    let lower = text.to_lowercase();
    let mut slots = Slots::default();
    for (id, name) in doctors {
        let surname = name
            .to_lowercase()
            .replace("dr.", "")
            .split_whitespace()
            .last()
            .unwrap_or_default()
            .to_string();
        if (!surname.is_empty() && lower.contains(&surname)) || lower.contains(id) {
            slots.doctor_id = Some(id.clone());
            break;
        }
    }
    slots.date = parse_date(text, today);
    let without_dates = remove_iso_dates(text);
    slots.slot = parse_time(&without_dates);
    slots.phone_last4 = phone_last4(&without_dates);
    if let Some(idx) = lower.find("apt-") {
        let rest: String = lower[idx..].chars().take(8).collect();
        slots.reference = Some(rest.to_uppercase());
    }
    slots.confirm = ["yes", "confirm", "haan", "sare", "ok confirm"]
        .iter()
        .any(|k| lower.contains(k));
    slots.cancel = lower.contains("cancel");
    if let Some(idx) = lower.find("name=") {
        let rest = &text[idx + 5..];
        let name: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
        if !name.is_empty() {
            slots.name = Some(name);
        }
    } else if let Some(idx) = lower.find("my name is ") {
        let rest = &text[idx + 11..];
        let name: String = rest
            .chars()
            .take_while(|c| c.is_alphabetic() || *c == ' ')
            .collect();
        let name = name.trim().to_string();
        if !name.is_empty() {
            slots.name = Some(name);
        }
    }
    slots
}

pub fn today_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    iso_from_days(secs.div_euclid(86_400))
}

pub fn extract_slots(text: &str, doctors: &[(String, String)]) -> Slots {
    extract_slots_with_today(text, &today_iso(), doctors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_digits_en_hi_te() {
        assert_eq!(extract_digits("nine eight seven six five"), "98765");
        assert_eq!(extract_digits("nau aath saat chhah paanch"), "98765");
        assert_eq!(extract_digits("tommidi enimidi edu aaru aidu"), "98765");
        assert_eq!(
            phone_last4("my number is nine eight seven six five four three two one zero").unwrap(),
            "3210"
        );
    }

    #[test]
    fn dates_relative_and_named() {
        let today = "2026-12-11"; // Friday
        assert_eq!(parse_date("tomorrow", today).unwrap(), "2026-12-12");
        assert_eq!(
            parse_date("kal appointment chahiye", today).unwrap(),
            "2026-12-12"
        );
        assert_eq!(parse_date("repu kavali", today).unwrap(), "2026-12-12");
        assert_eq!(
            parse_date("day after tomorrow", today).unwrap(),
            "2026-12-13"
        );
        assert_eq!(parse_date("15 december", today).unwrap(), "2026-12-15");
        assert_eq!(parse_date("december 15", today).unwrap(), "2026-12-15");
        assert_eq!(parse_date("2026-12-20", today).unwrap(), "2026-12-20");
        assert_eq!(parse_date("monday", today).unwrap(), "2026-12-14");
        assert_eq!(parse_date("next friday", today).unwrap(), "2026-12-18");
    }

    #[test]
    fn times_spoken_and_literal() {
        assert_eq!(parse_time("10:30").unwrap(), "10:30");
        assert_eq!(parse_time("ten thirty").unwrap(), "10:30");
        assert_eq!(parse_time("5 pm").unwrap(), "17:00");
        assert_eq!(parse_time("shaam paanch baje").unwrap(), "17:00");
        assert_eq!(parse_time("eleven").unwrap(), "11:00");
    }

    #[test]
    fn iso_date_digits_are_not_a_time_or_phone() {
        let doctors = vec![("dr-rao".to_string(), "Dr. Rao".to_string())];
        let s = extract_slots_with_today("book dr rao 2026-12-14", "2026-12-11", &doctors);
        assert_eq!(s.date.as_deref(), Some("2026-12-14"));
        assert_eq!(s.slot, None);
        assert_eq!(s.phone_last4, None);
    }

    #[test]
    fn slot_extraction_full_booking() {
        let doctors = vec![
            ("dr-rao".to_string(), "Dr. Rao".to_string()),
            ("dr-iyer".to_string(), "Dr. Iyer".to_string()),
        ];
        let s = extract_slots_with_today(
            "book dr rao tomorrow at ten thirty, my name is Asha, phone nine eight seven six five four three two one zero",
            "2026-12-11",
            &doctors,
        );
        assert_eq!(s.doctor_id.as_deref(), Some("dr-rao"));
        assert_eq!(s.date.as_deref(), Some("2026-12-12"));
        assert_eq!(s.slot.as_deref(), Some("10:30"));
        assert_eq!(s.name.as_deref(), Some("Asha"));
        assert_eq!(s.phone_last4.as_deref(), Some("3210"));
    }
}
