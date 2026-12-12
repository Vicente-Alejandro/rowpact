//! Byte-prefiltered, linear-time PII scanner with cryptographic/checksum verification.
//!
//! All regexes compile once via [`std::sync::LazyLock`] into finite automata (zero
//! backtracking) and are guarded by cheap ASCII byte pre-checks so normal clean text
//! skips regex evaluation entirely.

use std::sync::LazyLock;

use regex::Regex;

use crate::contract::PiiKind;

static EMAIL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}\b")
        .expect("email regex is statically valid")
});

static CREDIT_CARD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[^0-9])([0-9](?:[ \-]?[0-9]){12,18})(?:$|[^0-9])")
        .expect("credit card regex is statically valid")
});

static CL_RUT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[^0-9A-Za-z])(\d{1,2}\.?\d{3}\.?\d{3})-([0-9Kk])(?:$|[^0-9A-Za-z])")
        .expect("Chilean RUT regex is statically valid")
});

static US_SSN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[^0-9])(\d{3})-(\d{2})-(\d{4})(?:$|[^0-9])")
        .expect("US SSN regex is statically valid")
});

static PHONE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:^|[^0-9A-Za-z])(?:\+[1-9]\d{0,2}[\s.\-]?\(?\d{1,4}\)?[\s.\-]?\d{3,4}[\s.\-]?\d{3,4}|\(\d{2,4}\)[\s.\-]?\d{3,4}[\s.\-]?\d{4})(?:$|[^0-9A-Za-z])",
    )
    .expect("phone regex is statically valid")
});

/// Returns `true` if `text` contains a verified instance of the requested [`PiiKind`].
#[must_use]
pub fn contains_pii(text: &str, kind: PiiKind) -> bool {
    match kind {
        PiiKind::Email => contains_email(text),
        PiiKind::CreditCard => contains_credit_card(text),
        PiiKind::Phone => contains_phone(text),
        PiiKind::ClRut => contains_cl_rut(text),
        PiiKind::UsSsn => contains_us_ssn(text),
    }
}

/// Scans `text` against all specified `kinds` and returns the first match found.
#[must_use]
pub fn detect_first_pii(text: &str, kinds: &[PiiKind]) -> Option<PiiKind> {
    kinds.iter().copied().find(|&kind| contains_pii(text, kind))
}

/// Scans `text` against every known [`PiiKind`] (used during automatic contract inference).
#[must_use]
pub fn detect_all_pii(text: &str) -> Vec<PiiKind> {
    const ALL_KINDS: [PiiKind; 5] = [
        PiiKind::Email,
        PiiKind::CreditCard,
        PiiKind::ClRut,
        PiiKind::UsSsn,
        PiiKind::Phone,
    ];
    ALL_KINDS
        .into_iter()
        .filter(|&kind| contains_pii(text, kind))
        .collect()
}

fn contains_email(text: &str) -> bool {
    text.as_bytes().contains(&b'@') && EMAIL_RE.is_match(text)
}

fn contains_credit_card(text: &str) -> bool {
    let digit_count = text.bytes().filter(u8::is_ascii_digit).count();
    if digit_count < 13 {
        return false;
    }

    for captures in CREDIT_CARD_RE.captures_iter(text) {
        let Some(candidate) = captures.get(1) else {
            continue;
        };
        let mut digits = [0u8; 19];
        let mut len = 0usize;
        let mut all_zero = true;

        for byte in candidate.as_str().bytes() {
            if byte.is_ascii_digit() {
                if len >= digits.len() {
                    len = usize::MAX;
                    break;
                }
                let d = byte - b'0';
                if d != 0 {
                    all_zero = false;
                }
                digits[len] = d;
                len += 1;
            }
        }

        if (13..=19).contains(&len) && !all_zero && is_valid_luhn(&digits[..len]) {
            return true;
        }
    }

    false
}

/// Verifies a slice of base-10 digits (each in `0..=9`) against the Luhn checksum.
#[must_use]
pub fn is_valid_luhn(digits: &[u8]) -> bool {
    if digits.len() < 2 {
        return false;
    }
    let mut sum: u32 = 0;
    let mut double = false;
    for &digit in digits.iter().rev() {
        let mut value = u32::from(digit);
        if double {
            value *= 2;
            if value > 9 {
                value -= 9;
            }
        }
        sum += value;
        double = !double;
    }
    sum % 10 == 0
}

fn contains_cl_rut(text: &str) -> bool {
    if !text.as_bytes().contains(&b'-') {
        return false;
    }

    for captures in CL_RUT_RE.captures_iter(text) {
        let (Some(body), Some(dv)) = (captures.get(1), captures.get(2)) else {
            continue;
        };
        let Some(dv_char) = dv.as_str().chars().next() else {
            continue;
        };
        if is_valid_cl_rut(body.as_str(), dv_char) {
            return true;
        }
    }

    false
}

/// Verifies a Chilean RUT numeric body (dots permitted) against its Modulo-11 check digit.
#[must_use]
pub fn is_valid_cl_rut(body: &str, check_digit: char) -> bool {
    let mut number: u64 = 0;
    let mut digit_count = 0usize;
    for byte in body.bytes() {
        if byte == b'.' {
            continue;
        }
        if !byte.is_ascii_digit() {
            return false;
        }
        number = number
            .saturating_mul(10)
            .saturating_add(u64::from(byte - b'0'));
        digit_count += 1;
    }
    if !(7..=8).contains(&digit_count) || number < 1_000_000 {
        return false;
    }

    let mut sum: u64 = 0;
    let mut factor: u64 = 2;
    let mut rem = number;
    while rem > 0 {
        sum += (rem % 10) * factor;
        rem /= 10;
        factor = if factor == 7 { 2 } else { factor + 1 };
    }

    let expected = match 11 - (sum % 11) {
        11 => '0',
        10 => 'K',
        1 => '1',
        2 => '2',
        3 => '3',
        4 => '4',
        5 => '5',
        6 => '6',
        7 => '7',
        8 => '8',
        9 => '9',
        _ => return false,
    };

    check_digit.to_ascii_uppercase() == expected
}

fn contains_us_ssn(text: &str) -> bool {
    if !text.as_bytes().contains(&b'-') {
        return false;
    }

    for captures in US_SSN_RE.captures_iter(text) {
        let (Some(area), Some(group), Some(serial)) =
            (captures.get(1), captures.get(2), captures.get(3))
        else {
            continue;
        };
        let Ok(area_num) = area.as_str().parse::<u16>() else {
            continue;
        };
        let Ok(group_num) = group.as_str().parse::<u16>() else {
            continue;
        };
        let Ok(serial_num) = serial.as_str().parse::<u16>() else {
            continue;
        };
        let valid_area = area_num != 0 && area_num != 666 && area_num < 900;
        if valid_area && group_num != 0 && serial_num != 0 {
            return true;
        }
    }

    false
}

fn contains_phone(text: &str) -> bool {
    let bytes = text.as_bytes();
    if !bytes.contains(&b'+') && !bytes.contains(&b'(') {
        return false;
    }
    let digit_count = bytes.iter().filter(|b| b.is_ascii_digit()).count();
    digit_count >= 9 && PHONE_RE.is_match(text)
}

#[cfg(test)]
mod tests {
    use super::{contains_pii, is_valid_cl_rut, is_valid_luhn};
    use crate::contract::PiiKind;

    #[test]
    fn detects_emails_and_ignores_plain_text() {
        assert!(contains_pii(
            "Contact alice.smith@example.cl ASAP",
            PiiKind::Email
        ));
        assert!(!contains_pii(
            "Order #48219 processed cleanly",
            PiiKind::Email
        ));
        assert!(!contains_pii("invalid@localhost", PiiKind::Email));
    }

    #[test]
    fn validates_luhn_credit_cards_and_rejects_random_numbers() {
        // Standard Stripe/Visa Luhn test number
        assert!(contains_pii(
            "Paid with 4242-4242-4242-4242",
            PiiKind::CreditCard
        ));
        assert!(contains_pii("Card 4242424242424242", PiiKind::CreditCard));
        // Invalid Luhn check digit (last digit flipped)
        assert!(!contains_pii(
            "Ref 4242-4242-4242-4243",
            PiiKind::CreditCard
        ));
        // All zeros rejected
        assert!(!contains_pii("0000000000000000", PiiKind::CreditCard));
        assert!(is_valid_luhn(&[
            4, 2, 4, 2, 4, 2, 4, 2, 4, 2, 4, 2, 4, 2, 4, 2
        ]));
    }

    #[test]
    fn validates_chilean_rut_mod11_strictly() {
        // 11.111.111-1 is mathematically valid under Mod-11
        assert!(is_valid_cl_rut("11.111.111", '1'));
        assert!(is_valid_cl_rut("12345678", '5'));
        assert!(contains_pii(
            "Cliente RUT 12.345.678-5 confirmado",
            PiiKind::ClRut
        ));
        // Invalid check digit
        assert!(!contains_pii(
            "Cliente RUT 12.345.678-9 confirmado",
            PiiKind::ClRut
        ));
        // ISO date must not trigger RUT
        assert!(!contains_pii("2026-12-12", PiiKind::ClRut));
    }

    #[test]
    fn validates_us_ssn_and_rejects_invalid_ssa_ranges() {
        assert!(contains_pii("SSN: 123-45-6789", PiiKind::UsSsn));
        assert!(!contains_pii("ID: 000-45-6789", PiiKind::UsSsn));
        assert!(!contains_pii("ID: 666-45-6789", PiiKind::UsSsn));
        assert!(!contains_pii("ID: 901-45-6789", PiiKind::UsSsn));
    }

    #[test]
    fn detects_international_and_local_phones() {
        assert!(contains_pii("Call +56 9 8765 4321", PiiKind::Phone));
        assert!(contains_pii("Office (415) 555-2671", PiiKind::Phone));
        assert!(!contains_pii("Amount: 1234567890", PiiKind::Phone));
    }
}
