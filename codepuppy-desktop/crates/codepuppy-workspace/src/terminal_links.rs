//! The addresses a program gives apart from the texts that stand for them (OSC 8). What it writes in such a link gets the
//! number of the link into its cell, in characters that show nothing and take no column. So the number is wherever the
//! screen takes the cell, and gone with what stood there, and nobody has to follow either.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

/// The longest address, in bytes; what stands for a longer one is no link. Other terminals know the same limit.
const ADDRESS_BYTES: usize = 2083;
/// The longest name a program may give a link to join its parts.
const ID_BYTES: usize = 250;
/// Room for the addresses of one terminal, in bytes. Half of it is four names of 200 bytes in every line kept.
const ROOM: usize = 16 << 20;
/// What a link takes beside its texts.
const OWN_ROOM: usize = 64;
/// The reader of the screen takes a sequence apart at every `;`, and leaves out what is behind the last of 16 parts. The
/// first two are none of the address.
const PARTS: usize = 16 - 2;

/// The digits a number is written in. Unicode has them for characters to come that nobody sees, so no text has one.
const FIRST_DIGIT: u32 = 0xe_01f0;
const DIGITS: u32 = 0xe_0fff - FIRST_DIGIT + 1;
/// Digits of every number. A cell has room for them and for a letter with two accents.
const LENGTH: usize = 3;

pub(crate) fn is_digit(character: char) -> bool {
    (FIRST_DIGIT..FIRST_DIGIT + DIGITS).contains(&u32::from(character))
}

/// What is written behind a character to give its cell the number `link`.
pub(crate) fn digits(link: u64) -> String {
    let digit = |place: usize| (link / u64::from(DIGITS).pow(place as u32) % u64::from(DIGITS)) as u32;
    (0..LENGTH).filter_map(|place| char::from_u32(FIRST_DIGIT + digit(place))).collect()
}

/// The number of the link in what a cell has. One with too many accents had no room for all of it, and is in no link.
pub(crate) fn number_in(contents: &str) -> Option<u64> {
    let digits = contents.chars().filter(|character| is_digit(*character));
    let (mut number, mut place, mut count) = (0, 1, 0);
    for digit in digits.take(LENGTH) {
        number += u64::from(u32::from(digit) - FIRST_DIGIT) * place;
        place *= u64::from(DIGITS);
        count += 1;
    }
    (count == LENGTH).then_some(number)
}

/// What is seen of the contents of a cell.
pub(crate) fn seen(contents: &str) -> Cow<'_, str> {
    if contents.contains(is_digit) { Cow::Owned(contents.replace(is_digit, "")) } else { Cow::Borrowed(contents) }
}

/// A link as its program gave it.
#[derive(Debug, PartialEq, Eq)]
struct Named {
    /// Links of one address and one `id` are parts of the same one.
    id: Option<Box<[u8]>>,
    address: Box<str>,
}

impl Named {
    fn room(&self) -> usize {
        OWN_ROOM + self.address.len() + self.id.as_ref().map_or(0, |id| id.len())
    }
}

/// The links of one terminal.
#[derive(Debug, Default)]
pub(crate) struct NamedLinks {
    /// By number, the oldest first. None is given twice.
    kept: BTreeMap<u64, Named>,
    next: u64,
    /// The one the program writes in now.
    open: Option<u64>,
    /// What those kept take.
    room: usize,
}

impl NamedLinks {
    /// The program begins a link, or ends one when `address` is empty. It comes in the parts between its `;`.
    pub(crate) fn begin(&mut self, params: &[u8], address: &[&[u8]]) {
        self.open = None;
        // Its end may be missing. Another address than the one meant is worse than none.
        if address.len() >= PARTS {
            return;
        }
        let Ok(address) = String::from_utf8(address.join(&b';')) else { return };
        if address.is_empty() || address.len() > ADDRESS_BYTES || address.contains(char::is_control) {
            return;
        }
        let mut params = params.split(|byte| *byte == b':');
        let id = params.find_map(|param| param.strip_prefix(b"id="));
        let id = id.filter(|id| !id.is_empty() && id.len() <= ID_BYTES).map(Box::from);
        let named = Named { id, address: address.into() };
        self.room += named.room();
        self.kept.insert(self.next, named);
        self.open = Some(self.next);
        self.next += 1;
    }

    /// What is written from here on is in no link.
    pub(crate) fn end(&mut self) {
        self.open = None;
    }

    pub(crate) const fn open(&self) -> Option<u64> {
        self.open
    }

    pub(crate) fn address(&self, link: u64) -> Option<&str> {
        self.kept.get(&link).map(|named| &*named.address)
    }

    /// Whether two numbers are of one link: of the same beginning, or of two the program joined.
    pub(crate) fn is_same(&self, one: u64, other: u64) -> bool {
        let joins = |named: &Named| named.id.is_some() && self.kept.get(&other) == Some(named);
        one == other || self.kept.get(&one).is_some_and(joins)
    }

    #[cfg(test)]
    pub(crate) fn count(&self) -> usize {
        self.kept.len()
    }

    /// Whether they take more room than they may, so that it is time to [`Self::keep`] only some.
    pub(crate) const fn is_full(&self) -> bool {
        self.room > ROOM
    }

    /// Keeps the links that a cell still has, `used`, and the open one. Are they too many themselves, the oldest go, as
    /// lines do: their texts stay.
    pub(crate) fn keep(&mut self, used: &BTreeSet<u64>) {
        let open = self.open;
        self.kept.retain(|link, _| used.contains(link) || open == Some(*link));
        self.room = self.kept.values().map(Named::room).sum();
        while self.room > ROOM / 2
            && let Some((_, named)) = self.kept.pop_first()
        {
            self.room -= named.room();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn opened(links: &mut NamedLinks, params: &str, address: &str) -> Option<u64> {
        links.begin(params.as_bytes(), &address.as_bytes().split(|byte| *byte == b';').collect::<Vec<_>>());
        links.open()
    }

    #[test]
    fn a_number_is_read_from_a_cell_as_it_was_written_and_is_not_seen() {
        for number in [0, 1, 3599, 3600, 12_960_000, 46_655_999_999] {
            for letter in ["a", " ", "中", "e\u{301}"] {
                let cell = format!("{letter}{}", digits(number));
                assert_eq!((number_in(&cell), &*seen(&cell)), (Some(number), letter), "{number} behind {letter:?}");
            }
        }
        // An accent that came later stands behind it, and a cell that was full has only a part.
        let late = format!("e{}\u{301}", digits(7));
        assert_eq!((number_in(&late), &*seen(&late)), (Some(7), "e\u{301}"));
        let part: String = "e".chars().chain(digits(7).chars().take(2)).collect();
        assert_eq!((number_in(&part), &*seen(&part), number_in("e")), (None, "e", None));
    }

    #[test]
    fn an_address_is_whole_or_none() {
        let mut links = NamedLinks::default();
        let long = |bytes: usize| format!("https://{}", "a".repeat(bytes - 8));
        let parts = |count: usize| format!("https://example.com/{}", ";a=b".repeat(count));
        for (address, is_link) in [
            (long(ADDRESS_BYTES), true),
            (long(ADDRESS_BYTES + 1), false),
            (parts(12), true),
            (parts(13), false),
            (String::from("https://example.com/\u{7f}"), false),
            (String::new(), false),
        ] {
            let link = opened(&mut links, "", &address);
            assert_eq!(link.and_then(|link| links.address(link)), is_link.then_some(&*address), "{address}");
        }
        links.begin(b"", &[b"https://example.com/\xff"]);
        assert_eq!(links.open(), None);
    }

    #[test]
    fn parts_are_one_link_when_the_program_names_them_alike() {
        let mut links = NamedLinks::default();
        let mut link = |params, address| opened(&mut links, params, address).unwrap();
        let (one, two) = (link("id=x", "https://a.com"), link("k=v:id=x", "https://a.com"));
        let (other, elsewhere) = (link("id=y", "https://a.com"), link("id=x", "https://b.com"));
        let (alone, too) = (link("", "https://a.com"), link("id=", "https://a.com"));
        let named = "n".repeat(ID_BYTES + 1);
        let (long, longer) =
            (link(&format!("id={named}"), "https://a.com"), link(&format!("id={named}"), "https://a.com"));
        assert!(links.is_same(one, two) && links.is_same(alone, alone));
        for (one, two) in [(one, other), (one, elsewhere), (one, alone), (alone, too), (long, longer)] {
            assert!(!links.is_same(one, two), "{one} and {two}");
        }
    }

    #[test]
    fn what_no_cell_has_any_more_is_forgotten_and_the_oldest_go_when_there_are_too_many() {
        let width = ADDRESS_BYTES - 8;
        let address = |at: u64| format!("https://{at:0width$}");
        let mut links = NamedLinks::default();
        let mut used = BTreeSet::new();
        let mut count = 0;
        while !links.is_full() {
            let link = opened(&mut links, "", &address(count)).unwrap();
            used.extend((count % 4 == 0).then_some(link));
            count += 1;
        }
        links.keep(&used);
        let last = count - 1;
        assert_eq!(links.address(0), Some(&*address(0)), "a cell has it");
        assert_eq!((links.address(1), links.address(last)), (None, Some(&*address(last))), "the last one is open");
        assert!(!links.is_full());

        // Every cell has another one.
        while !links.is_full() {
            used.extend(opened(&mut links, "", &address(count)));
            count += 1;
        }
        links.keep(&used);
        assert_eq!((links.address(0), links.address(count - 1)), (None, Some(&*address(count - 1))));
        assert!(links.room <= ROOM / 2 && links.room > ROOM / 2 - 2 * ADDRESS_BYTES);
    }
}
