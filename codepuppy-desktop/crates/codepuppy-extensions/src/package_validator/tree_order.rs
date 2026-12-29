//! The order a package's files stand in for its digest: `a.path.localeCompare(b.path)` as `pluginTreeDigest`
//! (`packages/codepuppy-kernel/src/plugin-package.ts`) sorts them, which the published packages have theirs of.
//!
//! That is ICU root collation (CLDR, punctuation not ignorable, compared at tertiary strength), and printable ASCII is
//! modelled exactly: every character has one primary weight, letters share a primary with their other case, and lowercase
//! comes before uppercase at the tertiary level. Other characters would need tables this crate does not carry. They come
//! after all of ASCII by their code points, which is one order on every computer and not the kernel's ([`is_kernels`]).

use std::cmp::Ordering;

/// Printable ASCII in ICU root primary order; a letter's two cases share the primary.
const ASCII_PRIMARY_ORDER: &str = " _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$0123456789abcdefghijklmnopqrstuvwxyz";

/// Primary weight after every ASCII primary, for characters this table does not model.
const UNMODELLED_BASE: u32 = 0x100;

/// `(primary, tertiary)` of one character.
fn weights(c: char) -> (u32, u8) {
    let lower = c.to_ascii_lowercase();
    if c.is_ascii() {
        let index = ASCII_PRIMARY_ORDER.bytes().position(|byte| char::from(byte) == lower);
        if let Some(index) = index.and_then(|index| u32::try_from(index).ok()) {
            return (index, u8::from(c.is_ascii_uppercase()));
        }
    }
    (UNMODELLED_BASE.saturating_add(u32::from(c)), 0)
}

fn modelled(c: char) -> bool {
    c.is_ascii() && ASCII_PRIMARY_ORDER.contains(c.to_ascii_lowercase())
}

/// Primaries first, then tertiaries, then the code points as a final tie-break.
pub(super) fn order(a: &str, b: &str) -> Ordering {
    let primaries = |text: &str| text.chars().map(|c| weights(c).0).collect::<Vec<_>>();
    let tertiaries = |text: &str| text.chars().map(|c| weights(c).1).collect::<Vec<_>>();
    primaries(a).cmp(&primaries(b)).then_with(|| tertiaries(a).cmp(&tertiaries(b))).then_with(|| a.cmp(b))
}

/// Whether the modelled weights alone decide the order of `a` and `b`.
fn decided(a: &str, b: &str) -> bool {
    let mut left = a.chars();
    let mut right = b.chars();
    loop {
        match (left.next(), right.next()) {
            (Some(x), Some(y)) if x == y || (modelled(x) && modelled(y) && weights(x).0 == weights(y).0) => {}
            (Some(x), Some(y)) => return modelled(x) && modelled(y),
            // Equal primaries throughout; the case of modelled letters decides.
            (None, None) => return true,
            // The shorter string comes first once the rest has a primary weight, which every
            // modelled character has.
            (None, Some(next)) => return std::iter::once(next).chain(right).any(modelled),
            (Some(next), None) => return std::iter::once(next).chain(left).any(modelled),
        }
    }
}

/// Whether paths in this [`order`] are in that of the kernel too: no character that is not modelled decides it. If it does
/// not for any two that follow each other, it does not for any.
pub(super) fn is_kernels(sorted: &[&str]) -> bool {
    sorted.windows(2).all(|pair| !matches!(pair, [a, b] if !decided(a, b)))
}
