//! The order of the rows of a table, as `Intl.Collator("zh-Hans-CN")` of the released client has it.

use std::cmp::Ordering;
use std::sync::LazyLock;

/// What the rows of a [`DataTable`](super::DataTable) are sorted by.
#[derive(Clone, Debug)]
pub enum SortBy {
    Number(f64),
    Words(String),
}

impl PartialEq for SortBy {
    fn eq(&self, other: &SortBy) -> bool {
        match (self, other) {
            (Self::Number(one), Self::Number(other)) => one.total_cmp(other).is_eq(),
            (Self::Words(one), Self::Words(other)) => one == other,
            _ => false,
        }
    }
}

impl Eq for SortBy {}

impl From<i64> for SortBy {
    fn from(number: i64) -> SortBy {
        SortBy::Number(number as f64)
    }
}

impl From<f64> for SortBy {
    fn from(number: f64) -> SortBy {
        // There is one zero.
        SortBy::Number(number + 0.0)
    }
}

impl From<String> for SortBy {
    fn from(words: String) -> SortBy {
        SortBy::Words(words)
    }
}

/// The places of `values` from the first to the last, or the other way with `is_down`. What has no value is
/// last whichever way it is. Numbers are sorted by how large they are, but as words among words: one rule for
/// all of them, or there would be no order.
pub(crate) fn order_of(values: &[Option<SortBy>], is_down: bool) -> Vec<usize> {
    let numbers = || {
        let number = |value: &Option<SortBy>| match value {
            Some(SortBy::Number(number)) => Some(Some(*number)),
            Some(SortBy::Words(_)) => None,
            None => Some(None),
        };
        values.iter().map(number).collect::<Option<Vec<_>>>()
    };
    let words = || {
        let words = |value: &SortBy| match value {
            SortBy::Number(number) => pieces(&number.to_string()),
            SortBy::Words(words) => pieces(words),
        };
        values.iter().map(|value| value.as_ref().map(words)).collect::<Vec<_>>()
    };
    match numbers() {
        Some(numbers) => sorted(&numbers, is_down, f64::total_cmp),
        None => sorted(&words(), is_down, Ord::cmp),
    }
}

fn sorted<T>(values: &[Option<T>], is_down: bool, compare: impl Fn(&T, &T) -> Ordering) -> Vec<usize> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|one, other| match (&values[*one], &values[*other]) {
        (Some(one), Some(other)) if is_down => compare(other, one),
        (Some(one), Some(other)) => compare(one, other),
        (one, other) => one.is_none().cmp(&other.is_none()),
    });
    order
}

/// A piece of words, in the order the pieces have: 「第 2 章」 stands before 「第 10 章」, Chinese before Latin
/// letters, and capitals are letters like others.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Piece {
    Sign(u32),
    Number(u128),
    Chinese(u16),
    Letter(char),
}

/// The signs of a keyboard in their order. Other signs stand after them.
const SIGNS: &str = " _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

/// The words in which the first letter is not read as it is alone, each with the letter it stands before.
const JOINED: [(&str, char); 3] = [("藏文", '臓'), ("沈阳", '沈'), ("重庆", '崇')];

fn pieces(words: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut rest = words;
    while let Some(letter) = rest.chars().next() {
        let joined = JOINED.iter().find(|(word, _)| rest.starts_with(word));
        rest = &rest[joined.map_or(letter.len_utf8(), |(word, _)| word.len())..];
        match joined.and_then(|(_, next)| chinese(*next)) {
            Some(place) => pieces.push(Piece::Chinese(place - 1)),
            None => letter.to_lowercase().for_each(|letter| push(&mut pieces, letter)),
        }
    }
    pieces
}

fn push(pieces: &mut Vec<Piece>, letter: char) {
    let digit = letter.to_digit(10).map(u128::from);
    if let (Some(digit), Some(Piece::Number(number))) = (digit, pieces.last_mut()) {
        *number = number.saturating_mul(10).saturating_add(digit);
        return;
    }
    pieces.push(match (digit, chinese(letter)) {
        (Some(digit), _) => Piece::Number(digit),
        (None, Some(place)) => Piece::Chinese(place),
        (None, None) if letter.is_alphabetic() => Piece::Letter(letter),
        (None, None) => {
            let place = SIGNS.chars().position(|sign| sign == letter);
            Piece::Sign(place.map_or(letter as u32 + SIGNS.len() as u32, |place| place as u32))
        }
    });
}

/// The first of the letters in `pinyin.txt`, which has the 20 992 of the block from the first to the last in
/// their order.
const FIRST: usize = 0x4e00;

/// The place of a Chinese letter among the others, by how it is read. Before each of them is one free.
fn chinese(letter: char) -> Option<u16> {
    static PLACES: LazyLock<Vec<u16>> = LazyLock::new(|| {
        let letters = include_str!("pinyin.txt");
        let mut places = vec![u16::MAX; letters.chars().count()];
        for (place, letter) in (1..).step_by(2).zip(letters.chars()) {
            if let Some(held) = (letter as usize).checked_sub(FIRST).and_then(|at| places.get_mut(at)) {
                *held = place;
            }
        }
        places
    });
    PLACES.get((letter as usize).checked_sub(FIRST)?).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(values: &[SortBy], is_down: bool) -> Vec<usize> {
        order_of(&values.iter().cloned().map(Some).collect::<Vec<_>>(), is_down)
    }

    fn assert_sorted(sorted: &[&str]) {
        // Given from the last to the first: what stays where it was would show.
        let words: Vec<SortBy> = sorted.iter().rev().map(|words| (*words).to_owned().into()).collect();
        let order: Vec<_> = order(&words, false).into_iter().map(|at| words[at].clone()).collect();
        assert_eq!(order, sorted.iter().map(|words| (*words).to_owned().into()).collect::<Vec<SortBy>>());
    }

    /// Sorted by the collator of the released client, in its Chromium.
    #[test]
    fn words_are_sorted_as_the_released_client_sorts_them() {
        let cities = ["北京", "重庆", "第2", "第10", "第十", "广州", "上海", "行走", "音乐", "银行", "长沙"];
        assert_sorted(&[&["", " x", "1", "1.5", "1.25"], &cities[..], &["a1", "A2", "a10"]].concat());
        assert_sorted(&["安全档", "第 2 档", "第 10 档", "普通档", "旗舰档"]);
        assert_sorted(&["-x", "%", "123", "中文", "abc", "ABD", "e", "f"]);
        assert_sorted(&["安", "安 z", "安全", "安z"]);
        assert_sorted(&["a b", "a-b", "ab"]);
        // A letter that is read in two ways, in the three words where the collator knows it.
        assert_sorted(&[
            "藏",
            "充足",
            "冲",
            "虫",
            "重庆",
            "重庆市",
            "崇明",
            "宠物",
            "神",
            "沈阳",
            "沈阳市",
            "沈",
            "审",
        ]);
        assert_sorted(&["市冲", "市重庆", "市宠", "脏", "葬", "藏文", "重 庆", "重要"]);
    }

    #[test]
    fn numbers_are_sorted_by_their_size_and_what_has_no_value_is_last() {
        let numbers = [Some(12500.5678.into()), Some(1000.0.into()), Some((-3).into()), None, Some(1_000_000.into())];
        assert_eq!(order_of(&numbers, false), [2, 1, 0, 4, 3]);
        assert_eq!(order_of(&numbers, true), [4, 0, 1, 2, 3]);
        assert_eq!(order(&[1.5.into(), 1.25.into()], false), [1, 0]);
        // Among words a number is a word: there 1.25 stands after 1.7.
        let mixed: Vec<SortBy> = vec![1.25.into(), 1.5.into(), "1.7".to_owned().into(), "无".to_owned().into()];
        assert_eq!(order(&mixed, false), [1, 2, 0, 3]);
        // What is the same stays in the order it came.
        assert_eq!(order(&[1.into(), 0.into(), 1.into(), 0.into()], true), [0, 2, 1, 3]);
    }

    #[test]
    fn every_chinese_letter_has_a_place_of_its_own() {
        let mut places: Vec<_> = ('\u{4e00}'..='\u{9fff}').map(chinese).collect();
        places.sort_unstable();
        assert_eq!(places, (0..20_992).map(|place| Some(2 * place + 1)).collect::<Vec<_>>());
        assert_eq!([chinese('a'), chinese('，'), chinese('\u{a000}')], [None; 3]);
    }
}
