//! Which lines of one text became which of another.

use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;

/// So many lines may go and come between two texts for the shortest way from the one to the other to be looked
/// for. Beyond that the lines each of them has once are what holds them together.
const SHORTEST: usize = 200;
/// The diagonal of the places with as many lines of the one text behind them as of the other.
const MIDDLE: usize = SHORTEST + 1;

/// A place where the texts differ: the lines that go, and those that come instead. One of both may be none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Changed {
    pub(crate) before: Range<usize>,
    pub(crate) after: Range<usize>,
}

/// Every place where `before` and `after` differ, from the top. What lies between two of them is the same.
pub(crate) fn changed<T: Eq + Hash>(before: &[T], after: &[T]) -> Vec<Changed> {
    let mut found = Vec::new();
    compare(before, after, [0, 0], &mut found);
    found
}

/// [`changed`] for parts of the texts, which begin at the lines `old` and `new`.
fn compare<T: Eq + Hash>(before: &[T], after: &[T], [old, new]: [usize; 2], found: &mut Vec<Changed>) {
    let head = before.iter().zip(after).take_while(|(one, other)| one == other).count();
    let (before, after, old, new) = (&before[head..], &after[head..], old + head, new + head);
    let tail = before.iter().rev().zip(after.iter().rev()).take_while(|(one, other)| one == other).count();
    let (before, after) = (&before[..before.len() - tail], &after[..after.len() - tail]);
    let shortest = shortest(before, after);
    let is_known = shortest.is_some();
    let same = shortest.unwrap_or_else(|| once_in_both(before, after));
    // Where nothing holds the two together, all of the one went and all of the other came.
    let is_known = is_known || same.is_empty();
    let end = Same { before: before.len(), after: after.len(), count: 0 };
    let [mut gone, mut come] = [0, 0];
    for same in same.into_iter().chain([end]) {
        let begins = [old + gone, new + come];
        if !is_known {
            compare(&before[gone..same.before], &after[come..same.after], begins, found);
        } else if (gone, come) != (same.before, same.after) {
            found.push(Changed { before: begins[0]..old + same.before, after: begins[1]..new + same.after });
        }
        [gone, come] = [same.before + same.count, same.after + same.count];
    }
}

/// `count` lines that are the same in both texts, from these on.
#[derive(Clone, Copy)]
struct Same {
    before: usize,
    after: usize,
    count: usize,
}

/// What stays when the fewest lines go and come (Myers 1986). `None` when those are more than [`SHORTEST`].
fn shortest<T: Eq>(before: &[T], after: &[T]) -> Option<Vec<Same>> {
    // How far into `before` the longest way on each diagonal gets.
    let mut reached = vec![0_usize; 2 * MIDDLE + 1];
    let mut ways = Vec::new();
    for steps in 0..=SHORTEST {
        ways.push(reached.clone());
        for diagonal in (MIDDLE - steps..=MIDDLE + steps).step_by(2) {
            let from = came_from(&reached, steps, diagonal);
            let mut old = reached[from] + usize::from(from < diagonal);
            let mut new = old + MIDDLE - diagonal;
            while old < before.len() && new < after.len() && before[old] == after[new] {
                [old, new] = [old + 1, new + 1];
            }
            reached[diagonal] = old;
            if old >= before.len() && new >= after.len() {
                return Some(way_back(&ways, [before.len(), after.len()]));
            }
        }
    }
    None
}

/// The diagonal the longest way on `diagonal` came from with the last of its `steps`: the one above when a line
/// came, the one below when a line went.
fn came_from(reached: &[usize], steps: usize, diagonal: usize) -> usize {
    let is_lowest = diagonal == MIDDLE - steps;
    let comes = is_lowest || (diagonal != MIDDLE + steps && reached[diagonal - 1] < reached[diagonal + 1]);
    if comes { diagonal + 1 } else { diagonal - 1 }
}

/// What stayed on the way that ends at the lines `old` and `new`. `ways` says before each step how far every
/// diagonal had got.
fn way_back(ways: &[Vec<usize>], [mut old, mut new]: [usize; 2]) -> Vec<Same> {
    let mut same = Vec::new();
    for (steps, reached) in ways.iter().enumerate().rev() {
        let diagonal = old + MIDDLE - new;
        let from = came_from(reached, steps, diagonal);
        let begin = reached[from] + usize::from(from < diagonal);
        if old > begin {
            same.push(Same { before: begin, after: begin + MIDDLE - diagonal, count: old - begin });
        }
        if steps > 0 {
            [old, new] = [reached[from], reached[from] + MIDDLE - from];
        }
    }
    same.reverse();
    same
}

/// The lines each text has once, as many of them as stand in the same order in both.
fn once_in_both<T: Eq + Hash>(before: &[T], after: &[T]) -> Vec<Same> {
    // How often each text has a line, and where the last time.
    let mut places: HashMap<&T, [(usize, usize); 2]> = HashMap::new();
    for (text, lines) in [before, after].into_iter().enumerate() {
        for (at, line) in lines.iter().enumerate() {
            let place = &mut places.entry(line).or_default()[text];
            *place = (place.0 + 1, at);
        }
    }
    let once = places.values().filter(|[old, new]| (old.0, new.0) == (1, 1));
    let mut both: Vec<[usize; 2]> = once.map(|[old, new]| [old.1, new.1]).collect();
    both.sort_unstable();
    // For each length the row in order that ends first, by the last of it.
    let mut rows: Vec<usize> = Vec::new();
    let mut before_it = vec![None; both.len()];
    for (index, [_, new]) in both.iter().enumerate() {
        let length = rows.partition_point(|last| both[*last][1] < *new);
        before_it[index] = length.checked_sub(1).map(|shorter| rows[shorter]);
        match rows.get_mut(length) {
            Some(last) => *last = index,
            None => rows.push(index),
        }
    }
    let row = std::iter::successors(rows.last().copied(), |index| before_it[*index]);
    let mut same: Vec<Same> =
        row.map(|index| Same { before: both[index][0], after: both[index][1], count: 1 }).collect();
    same.reverse();
    same
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// `before` with every change that was found made in it.
    fn made(before: &[u32], after: &[u32], places: &[Changed]) -> Vec<u32> {
        let mut text = Vec::new();
        let mut from = 0;
        for place in places {
            text.extend(&before[from..place.before.start]);
            text.extend(&after[place.after.clone()]);
            from = place.before.end;
        }
        text.extend(&before[from..]);
        text
    }

    fn lines_changed(places: &[Changed]) -> usize {
        places.iter().map(|place| place.before.len() + place.after.len()).sum()
    }

    #[test]
    fn only_what_differs_is_found_and_all_of_it() {
        let place = |before, after| Changed { before, after };
        assert_eq!(changed::<u32>(&[], &[]), []);
        assert_eq!(changed(&[1, 2], &[1, 2]), []);
        assert_eq!(changed(&[], &[1, 2]), [place(0..0, 0..2)]);
        assert_eq!(changed(&[1, 2], &[]), [place(0..2, 0..0)]);
        assert_eq!(changed(&[1, 2, 3], &[1, 9, 3]), [place(1..2, 1..2)]);
        let numbers: Vec<u32> = (0..300).collect();
        let mut both = numbers.clone();
        (both[0], both[299]) = (900, 901);
        assert_eq!(changed(&numbers, &both), [place(0..1, 0..1), place(299..300, 299..300)]);
        // The same when no line tells where it is.
        let mut alike = vec![7; 300];
        (alike[0], alike[299]) = (1, 2);
        let places = changed(&[7; 300], &alike);
        assert_eq!((lines_changed(&places), made(&[7; 300], &alike, &places)), (4, alike));
    }

    /// Texts made by a rule of their own: what is found leads from the one to the other, and in as few lines as a
    /// look at every pair of lines finds.
    #[test]
    fn the_places_lead_from_the_one_text_to_the_other() {
        let mut seed = 7_u32;
        let mut next = |below: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % below
        };
        for round in 0..300 {
            let kinds = 2 + round % 9;
            let mut text = |length: u32| -> Vec<u32> { (0..length).map(|_| next(kinds)).collect() };
            let (before, after) = (text(round % 23), text(round % 19));
            let places = changed(&before, &after);
            assert_eq!(made(&before, &after, &places), after, "{before:?} {after:?}");
            let mut longest = vec![vec![0_usize; after.len() + 1]; before.len() + 1];
            for (i, old) in before.iter().enumerate() {
                for (j, new) in after.iter().enumerate() {
                    let either = longest[i][j + 1].max(longest[i + 1][j]);
                    longest[i + 1][j + 1] = if old == new { longest[i][j] + 1 } else { either };
                }
            }
            let fewest = before.len() + after.len() - 2 * longest[before.len()][after.len()];
            assert_eq!(lines_changed(&places), fewest, "{before:?} {after:?}");
        }
    }

    /// More went and came than the shortest way is looked for, all over the text: what stayed is not said to have
    /// changed.
    #[test]
    fn many_changes_in_a_long_text_are_still_told_apart() {
        let before: Vec<u32> = (0..20_000).collect();
        let after: Vec<u32> = before.iter().map(|line| if line % 10 == 3 { line + 100_000 } else { *line }).collect();
        let places = changed(&before, &after);
        assert_eq!((places.len(), lines_changed(&places)), (2_000, 4_000));
        assert_eq!(made(&before, &after, &places), after);
        // Nothing is the same.
        let other: Vec<u32> = (50_000..50_500).collect();
        assert_eq!(changed(&before[..500], &other), [Changed { before: 0..500, after: 0..500 }]);
    }
}
