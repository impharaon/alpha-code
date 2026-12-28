//! Text encodings of the published catalog and connection documents: strict base64, ISO 8601 UTC
//! timestamps and the ed25519 `SubjectPublicKeyInfo` a signing key is published as.

use codepuppy_contracts::primitives::UtcTimestamp;
use serde::{Deserialize, Deserializer, de};

/// The DER prefix of an ed25519 `SubjectPublicKeyInfo` (RFC 8410 §4).
const ED25519_SPKI_PREFIX: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];
const DAY_MILLIS: i64 = 86_400_000;

/// Decodes padded standard base64 (RFC 4648 §4). `None` for any other character, missing padding or
/// non-zero trailing bits, so one byte string has exactly one accepted text.
pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    fn sextet(byte: u8) -> Option<u32> {
        Some(u32::from(match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        }))
    }
    let (groups, rest) = text.as_bytes().as_chunks::<4>();
    if !rest.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(groups.len() * 3);
    for (index, group) in groups.iter().enumerate() {
        let padding = group.iter().rev().take_while(|byte| **byte == b'=').count();
        if padding > 2 || (padding > 0 && index + 1 != groups.len()) {
            return None;
        }
        let mut word = 0;
        for byte in &group[..4 - padding] {
            word = (word << 6) | sextet(*byte)?;
        }
        word <<= 6 * padding;
        let [_, bytes @ ..] = word.to_be_bytes();
        if bytes[3 - padding..].iter().any(|byte| *byte != 0) {
            return None;
        }
        out.extend_from_slice(&bytes[..3 - padding]);
    }
    Some(out)
}

/// Padded standard base64 of `bytes`, which [`decode_base64`] reads back.
pub fn encode_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let word = (0..3).fold(0_u32, |word, at| (word << 8) | u32::from(group.get(at).copied().unwrap_or_default()));
        for at in 0..4 {
            let sextet = (word >> (18 - 6 * at)) & 63;
            out.push(if at > group.len() { '=' } else { char::from(ALPHABET[sextet as usize]) });
        }
    }
    out
}

/// Lowercase hexadecimal of `bytes`.
pub fn encode_lower_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The `SubjectPublicKeyInfo` DER of a raw ed25519 key; a key id is the SHA-256 of these bytes.
pub fn ed25519_spki(raw: &[u8]) -> Vec<u8> {
    [ED25519_SPKI_PREFIX.as_slice(), raw].concat()
}

/// The raw key inside a base64 ed25519 `SubjectPublicKeyInfo`.
pub fn raw_ed25519_key(spki_base64: &str) -> Option<[u8; 32]> {
    decode_base64(spki_base64)?.strip_prefix(&ED25519_SPKI_PREFIX)?.try_into().ok()
}

/// Days from 1970-01-01 of a proleptic Gregorian date (Hinnant, `days_from_civil`).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468
}

/// The inverse of [`days_from_civil`]: `(year, month, day)`.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    (year_of_era + era * 400 + i64::from(month <= 2), month, day)
}

/// An RFC 3339 instant in UTC (`2026-07-13T00:00:00.000Z`), the form every published document uses.
pub fn parse_iso_utc(text: &str) -> Option<UtcTimestamp> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let digits = |text: &str, width: usize| {
        (text.len() == width && text.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| text.parse::<i64>().ok())
            .flatten()
    };
    let mut date = date.splitn(3, '-');
    let (year, month, day) = (digits(date.next()?, 4)?, digits(date.next()?, 2)?, digits(date.next()?, 2)?);
    let (clock, fraction) = time.split_once('.').map_or((time, None), |(clock, fraction)| (clock, Some(fraction)));
    let mut clock = clock.splitn(3, ':');
    let (hour, minute, second) = (digits(clock.next()?, 2)?, digits(clock.next()?, 2)?, digits(clock.next()?, 2)?);
    let millis = match fraction {
        None => 0,
        Some(text) if !text.is_empty() && text.len() <= 9 && text.bytes().all(|byte| byte.is_ascii_digit()) => {
            format!("{text:0<3}")[..3].parse().ok()?
        }
        Some(_) => return None,
    };
    let days = days_from_civil(year, month, day);
    if !(1..=12).contains(&month) || civil_from_days(days) != (year, month, day) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some(UtcTimestamp::from_epoch_millis(days * DAY_MILLIS + ((hour * 60 + minute) * 60 + second) * 1_000 + millis))
}

/// `at` as `Date.prototype.toISOString` writes it.
pub fn format_iso_utc(at: UtcTimestamp) -> String {
    let (days, rest) = (at.epoch_millis().div_euclid(DAY_MILLIS), at.epoch_millis().rem_euclid(DAY_MILLIS));
    let (year, month, day) = civil_from_days(days);
    let (hour, minute) = (rest / 3_600_000, rest / 60_000 % 60);
    let (second, millis) = (rest / 1_000 % 60, rest % 1_000);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// `#[serde(with)]` for a published timestamp.
pub mod iso_utc {
    use super::{Deserialize, Deserializer, UtcTimestamp, de, parse_iso_utc};

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<UtcTimestamp, D::Error> {
        let text = String::deserialize(deserializer)?;
        parse_iso_utc(&text).ok_or_else(|| de::Error::custom("expected a UTC date-time"))
    }

    /// An optional member: absent is `None`, `null` is refused.
    pub fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<UtcTimestamp>, D::Error> {
        deserialize(deserializer).map(Some)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc_4648_and_has_one_spelling_per_value() {
        for (text, bytes) in [("", ""), ("Zg==", "f"), ("Zm8=", "fo"), ("Zm9v", "foo"), ("Zm9vYmFy", "foobar")] {
            assert_eq!(decode_base64(text).as_deref(), Some(bytes.as_bytes()), "{text}");
        }
        for refused in ["Zg", "Zg=", "Zh==", "Zm9=", "Zg==Zm9v", "====", "Z===", "Zm9\n", "Zm-_"] {
            assert_eq!(decode_base64(refused), None, "{refused}");
        }
    }

    #[test]
    fn published_timestamps_round_trip_through_epoch_millis() {
        for (text, millis) in [
            ("1970-01-01T00:00:00.000Z", 0),
            ("2024-02-29T23:59:59.999Z", 1_709_251_199_999),
            ("2026-07-13T00:00:00.000Z", 1_783_900_800_000),
            ("2036-01-01T00:00:00.000Z", 2_082_758_400_000),
        ] {
            let at = UtcTimestamp::from_epoch_millis(millis);
            assert_eq!(parse_iso_utc(text), Some(at), "{text}");
            assert_eq!(format_iso_utc(at), text);
        }
        assert_eq!(parse_iso_utc("2026-07-13T00:00:00Z"), parse_iso_utc("2026-07-13T00:00:00.000Z"));
        for refused in [
            "2026-02-29T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-07-13T24:00:00Z",
            "2026-07-13 00:00:00Z",
            "2026-07-13T00:00:00",
            "2026-07-13T00:00:00.Z",
            "+026-07-13T00:00:00Z",
        ] {
            assert_eq!(parse_iso_utc(refused), None, "{refused}");
        }
    }
}
