//! The order `pluginTreeDigest` (`packages/codepuppy-kernel/src/plugin-package.ts`) sorts tree
//! nodes in: `a.path.localeCompare(b.path)`, which is ICU root collation (CLDR, punctuation not
//! ignorable, compared at tertiary strength).
//!
//! Printable ASCII, its full-width forms, Chinese punctuation and the unified Han characters are
//! modelled exactly, as `testdata/generate-tree-order.ts` recorded them from the runtime of the
//! engine. Every character has one primary weight. Curly quotes share that of the straight ones and
//! come after them at the secondary level; the two cases of a letter, and a full-width form and the
//! plain one, share theirs and are told apart at the tertiary level.
//! Other characters need the CLDR tables this crate does not carry: an accented letter sorts with
//! its base letter (`é` before `f`), kana and Hangul before Han and CJK Extension A after the unified
//! Han block. They are given a primary after every modelled character, ordered by code point, which
//! keeps [`kernel_order`] a total order. [`undecided_pair`] reports when such a character decides the
//! order of two paths, so the order is not proven to be the kernel's.

use std::cmp::Ordering;
use std::sync::LazyLock;

/// What is modelled beside Han, in ICU root primary order; a letter's two cases share the primary.
const PRIMARY_ORDER: &str =
    " _-–—,、;:!?.。·'\"()[]{}〈〉《》「」『』【】〔〕@*/\\&#%`^+<=>|~$0123456789abcdefghijklmnopqrstuvwxyz";

/// Primary weight of the first Han character, after all of those.
const HAN_BASE: u32 = 0x100;

/// Primary weight after every Han one, for characters this table does not model.
const UNMODELLED_BASE: u32 = 0x1_0000;

/// How far a full-width form is from the plain one.
const FULL_WIDTH: u32 = 0xfee0;

/// The Han characters in runs that are in the order of their code points: the first and the last of
/// a run, and how many characters come before it. By the first.
static HAN: LazyLock<Vec<(u32, u32, u32)>> = LazyLock::new(|| {
    let (mut runs, mut before) = (Vec::new(), 0);
    for run in include_str!("../../assets/han-order.txt").split_whitespace() {
        let (first, more) = run.split_once('+').unwrap_or((run, "0"));
        if let (Ok(first), Ok(more)) = (u32::from_str_radix(first, 16), more.parse::<u32>()) {
            runs.push((first, first + more, before));
            before += more + 1;
        }
    }
    runs.sort_unstable();
    runs
});

/// `(primary, secondary, tertiary)` of a character that is modelled.
fn weights(c: char) -> Option<(u32, u8, u8)> {
    let (plain, accent) = match c {
        '‘' => ('\'', 1),
        '’' => ('\'', 2),
        '“' => ('"', 1),
        '”' => ('"', 2),
        '\u{3000}' => (' ', 0),
        '\u{ff01}'..='\u{ff5e}' => (char::from_u32(u32::from(c) - FULL_WIDTH)?, 0),
        _ => (c, 0),
    };
    let point = u32::from(c);
    let lower = plain.to_ascii_lowercase();
    if let Some(primary) = PRIMARY_ORDER.chars().position(|known| known == lower) {
        let is_wide = plain != c && accent == 0;
        let tertiary = 2 * u8::from(plain.is_ascii_uppercase()) + u8::from(is_wide);
        return Some((u32::try_from(primary).ok()?, accent, tertiary));
    }
    let run = HAN.partition_point(|(first, ..)| *first <= point).checked_sub(1)?;
    let (first, last, before) = *HAN.get(run)?;
    (point <= last).then(|| (HAN_BASE + before + (point - first), 0, 0))
}

/// Total order matching `localeCompare` whenever [`undecided_pair`] finds no undecided pair:
/// primaries first, then secondaries, then tertiaries, then the code points as a final tie-break.
pub(super) fn kernel_order(a: &str, b: &str) -> Ordering {
    let levels = |text: &str| {
        let (mut primaries, mut secondaries, mut tertiaries) = (Vec::new(), Vec::new(), Vec::new());
        for c in text.chars() {
            let unmodelled = (UNMODELLED_BASE.saturating_add(u32::from(c)), 0, 0);
            let (primary, secondary, tertiary) = weights(c).unwrap_or(unmodelled);
            primaries.push(primary);
            secondaries.push(secondary);
            tertiaries.push(tertiary);
        }
        (primaries, secondaries, tertiaries)
    };
    levels(a).cmp(&levels(b)).then_with(|| a.cmp(b))
}

/// Whether the modelled weights alone decide the order of `a` and `b`.
fn decided(a: &str, b: &str) -> bool {
    let is_modelled = |c: char| weights(c).is_some();
    let share_primary = |x, y| weights(x).zip(weights(y)).is_some_and(|(x, y)| x.0 == y.0);
    let mut left = a.chars();
    let mut right = b.chars();
    loop {
        match (left.next(), right.next()) {
            (Some(x), Some(y)) if x == y || share_primary(x, y) => {}
            (Some(x), Some(y)) => return is_modelled(x) && is_modelled(y),
            // Equal primaries throughout; what is left of the modelled ones decides.
            (None, None) => return true,
            // The shorter string comes first once the rest has a primary weight, which every
            // modelled character has.
            (None, Some(next)) => return std::iter::once(next).chain(right).any(is_modelled),
            (Some(next), None) => return std::iter::once(next).chain(left).any(is_modelled),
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
