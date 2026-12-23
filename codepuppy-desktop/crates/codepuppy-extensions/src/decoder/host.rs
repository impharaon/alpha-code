//! The host of an `http` or `https` address, as the WHATWG URL standard reads it
//! (<https://url.spec.whatwg.org/#host-parsing>): percent-decoded, in ASCII, and an IPv4 address as soon as
//! its last label is a number.
//!
//! What the standard takes from the UTS #46 tables is left out, because this crate carries no Unicode
//! tables: which letters are unassigned or ignored, and where marks, joiners and right-to-left letters may
//! stand. Such a name is accepted here; the engines of the kernel differ among each other there as well.

/// Whether `host`, which is not in brackets, names a place.
pub(super) fn is_web_host(host: &str) -> bool {
    let Some(domain) = percent_decoded(host) else { return false };
    let domain: String = domain.chars().flat_map(|c| ascii_form(c).to_lowercase()).collect();
    let refused = |c: char| c.is_ascii_control() || " #/:<>?@[\\]^|%".contains(c) || never_in_a_name(c);
    if domain.is_empty() || domain.contains(refused) {
        return false;
    }
    let named = domain.split('.').filter_map(|label| label.strip_prefix("xn--")).all(is_punycode_name);
    let mut labels: Vec<&str> = domain.split('.').collect();
    if labels.len() > 1 && labels.last() == Some(&"") {
        labels.pop();
    }
    let last = labels.last().copied().unwrap_or_default();
    let number = !last.is_empty() && last.bytes().all(|byte| byte.is_ascii_digit()) || ipv4_number(last).is_some();
    named && (!number || is_ipv4(&labels))
}

/// `%41` is `A`. A `%` before anything else stays, and what is not UTF-8 afterwards is no name.
fn percent_decoded(host: &str) -> Option<String> {
    let bytes = host.as_bytes();
    let digit = |at: usize| bytes.get(at).and_then(|byte| char::from(*byte).to_digit(16));
    let (mut decoded, mut at) = (Vec::with_capacity(bytes.len()), 0);
    while let Some(byte) = bytes.get(at) {
        let encoded = (*byte == b'%').then(|| Some(digit(at + 1)? * 16 + digit(at + 2)?)).flatten();
        decoded.push(encoded.and_then(|byte| u8::try_from(byte).ok()).unwrap_or(*byte));
        at += if encoded.is_some() { 3 } else { 1 };
    }
    String::from_utf8(decoded).ok()
}

/// Full-width letters and the other full stops stand for the ASCII ones.
fn ascii_form(c: char) -> char {
    match c {
        '\u{3002}' | '\u{ff61}' => '.',
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(u32::from(c) - 0xfee0).unwrap_or(c),
        _ => c,
    }
}

/// Control characters, private ones and those that are none.
fn never_in_a_name(c: char) -> bool {
    let code = u32::from(c);
    c.is_control()
        || matches!(code, 0xe000..=0xf8ff | 0xf_0000..)
        || matches!(code, 0xfdd0..=0xfdef)
        || code & 0xfffe == 0xfffe
}

/// One to four numbers. The last one fills the bytes that the others leave.
fn is_ipv4(parts: &[&str]) -> bool {
    let Some(numbers) = parts.iter().map(|part| ipv4_number(part)).collect::<Option<Vec<u64>>>() else { return false };
    let Some((last, before)) = numbers.split_last() else { return false };
    before.len() < 4 && before.iter().all(|number| *number < 256) && *last < 1 << (8 * (4 - before.len()))
}

/// A decimal number, an octal one after `0` or a hexadecimal one after `0x`, which may be left empty.
fn ipv4_number(part: &str) -> Option<u64> {
    let (digits, radix) = match (part.strip_prefix("0x"), part.strip_prefix('0')) {
        (Some(digits), _) => (digits, 16),
        (None, Some(digits)) if !digits.is_empty() => (digits, 8),
        _ if part.is_empty() => return None,
        _ => (part, 10),
    };
    // Too large for an address stays too large.
    digits.chars().try_fold(0_u64, |number, c| {
        Some(number.saturating_mul(u64::from(radix)).saturating_add(u64::from(c.to_digit(radix)?)))
    })
}

/// Whether what follows `xn--` is a name in lower case that needed encoding (RFC 3492). Cherokee is the one
/// script that names keep in capitals.
fn is_punycode_name(encoded: &str) -> bool {
    let Some(name) = punycode_decoded(encoded) else { return false };
    let lower = |c: char| c.to_lowercase().eq([c]) || matches!(c, '\u{13a0}'..='\u{13f5}');
    !name.iter().all(char::is_ascii) && name.iter().all(|c| !never_in_a_name(*c) && lower(*c))
}

fn punycode_decoded(encoded: &str) -> Option<Vec<char>> {
    const BASE: u32 = 36;
    const T_MIN: u32 = 1;
    const T_MAX: u32 = 26;
    let (basic, deltas) = match encoded.rfind('-') {
        Some(at) if at > 0 => (&encoded[..at], &encoded[at + 1..]),
        _ => ("", encoded),
    };
    if !basic.is_ascii() {
        return None;
    }
    let mut name: Vec<char> = basic.chars().collect();
    let (mut code, mut at, mut bias) = (128_u32, 0_u32, 72_u32);
    let mut digits = deltas.chars().peekable();
    while digits.peek().is_some() {
        let before = at;
        let mut weight = 1_u32;
        for step in (BASE..).step_by(36) {
            let digit = match digits.next()? {
                c @ 'a'..='z' => u32::from(c) - u32::from('a'),
                c @ '0'..='9' => u32::from(c) - u32::from('0') + 26,
                _ => return None,
            };
            at = at.checked_add(digit.checked_mul(weight)?)?;
            let threshold = step.saturating_sub(bias).clamp(T_MIN, T_MAX);
            if digit < threshold {
                break;
            }
            weight = weight.checked_mul(BASE - threshold)?;
        }
        let length = u32::try_from(name.len()).ok()?.checked_add(1)?;
        let mut delta = (at - before) / if before == 0 { 700 } else { 2 };
        delta += delta / length;
        let mut rounds = 0;
        while delta > (BASE - T_MIN) * T_MAX / 2 {
            delta /= BASE - T_MIN;
            rounds += BASE;
        }
        bias = rounds + (BASE - T_MIN + 1) * delta / (delta + 38);
        code = code.checked_add(at / length)?;
        at %= length;
        name.insert(usize::try_from(at).ok()?, char::from_u32(code)?);
        at += 1;
    }
    Some(name)
}
