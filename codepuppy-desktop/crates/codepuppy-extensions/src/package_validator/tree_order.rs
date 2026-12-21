//! The order `pluginTreeDigest` (`packages/codepuppy-kernel/src/plugin-package.ts`) sorts tree
//! nodes in: `a.path.localeCompare(b.path)`, which is ICU root collation (CLDR, punctuation not
//! ignorable, compared at tertiary strength).
//!
//! Printable ASCII is modelled exactly: every character has one primary weight, letters share a
//! primary with their other case, and lowercase comes before uppercase at the tertiary level.
//! Other characters need the CLDR tables this crate does not carry: an accented letter sorts with
//! its base letter (`é` before `f`), full-width punctuation with ASCII punctuation (`（` before
//! `a`), Hangul before Han and CJK Extension A after the unified Han block. They are given a
//! primary after every ASCII character, ordered by code point, which keeps [`kernel_order`] a
//! total order. [`undecided_pair`] reports when such a character decides the order of two
//! paths, so the order is not proven to be the kernel's.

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

/// Total order matching `localeCompare` whenever [`undecided_pair`] finds no undecided pair:
/// primaries first, then tertiaries, then the code points as a final tie-break.
pub(super) fn kernel_order(a: &str, b: &str) -> Ordering {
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

/// The first adjacent pair of `sorted` (sorted by [`kernel_order`]) whose order depends on a
/// character this module does not model. If no adjacent pair does, no pair does.
pub(super) fn undecided_pair<'a>(sorted: &[&'a str]) -> Option<(&'a str, &'a str)> {
    sorted.windows(2).find_map(|pair| match pair {
        [a, b] if !decided(a, b) => Some((*a, *b)),
        _ => None,
    })
}
