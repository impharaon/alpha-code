//! What a search shows of the things that can be opened: the rules of the released client
//! (`features/command-palette/search.ts`).

use crate::icons::IconName;

/// What the things are of, in the order they stand in without a word to search for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PaletteGroup {
    Settings,
    Chats,
    /// The engine found them and says which fits best.
    Files,
    Extensions,
    Commands,
}

impl PaletteGroup {
    const ALL: [PaletteGroup; 5] = [Self::Settings, Self::Chats, Self::Files, Self::Extensions, Self::Commands];
}

/// One thing that can be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteItem {
    pub group: PaletteGroup,
    pub icon: IconName,
    pub label: String,
    /// Where it is, after its name.
    pub place: Option<String>,
    /// When it was, or what opening it does, at the end of its line.
    pub end: Option<String>,
    /// Words it is found by and does not show.
    pub keywords: Vec<String>,
}

impl PaletteItem {
    pub fn new(group: PaletteGroup, icon: IconName, label: impl Into<String>) -> PaletteItem {
        PaletteItem { group, icon, label: label.into(), place: None, end: None, keywords: Vec::new() }
    }
}

/// How many of a group are shown, and how many while there is nothing to search for.
const SHOWN: usize = 6;
const SHOWN_AT_FIRST: usize = 4;

/// `text` as it is compared: small letters, and those as wide as a Chinese character as the usual ones. Each
/// letter comes with the place in `text` it stands at.
fn folded(text: &str) -> Vec<(usize, char)> {
    let usual = |letter: char| match letter {
        '\u{3000}' => ' ',
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(u32::from(letter) - 0xfee0).unwrap_or(letter),
        _ => letter,
    };
    text.char_indices().flat_map(|(at, letter)| usual(letter).to_lowercase().map(move |letter| (at, letter))).collect()
}

fn letters(text: &str) -> Vec<char> {
    folded(text).into_iter().map(|(_, letter)| letter).collect()
}

/// Where `sought` begins in `text`, every time it is there.
fn places<'a>(sought: &'a [char], text: &'a [char]) -> impl Iterator<Item = usize> + 'a {
    text.windows(sought.len().max(1)).enumerate().filter(move |(_, part)| *part == sought).map(|(at, _)| at)
}

/// How well `text` fits `sought`: the same, its beginning, the beginning of a word in it, somewhere in it, its
/// letters one after another.
fn fit(sought: &[char], text: &str) -> u32 {
    let text = letters(text);
    let begins_word =
        |at: usize| at == 0 || matches!(text[at - 1], '/' | '.' | '_' | '-') || text[at - 1].is_whitespace();
    let mut rest = text.iter();
    if text == sought {
        100
    } else if text.starts_with(sought) {
        80
    } else if places(sought, &text).any(begins_word) {
        60
    } else if places(sought, &text).next().is_some() {
        40
    } else if !text.is_empty() && sought.iter().all(|letter| rest.any(|other| other == letter)) {
        10
    } else {
        0
    }
}

/// How well `item` fits `sought`: its name counts for more than its other words. 0 is not at all.
fn score(sought: &[char], item: &PaletteItem) -> u32 {
    let others = item.keywords.iter().chain(&item.place).map(|words| 6 * fit(sought, words));
    others.chain([10 * fit(sought, &item.label)]).max().unwrap_or(0)
}

/// Which of `items` are shown for `query`, as they stand there: group by group, the best first. Without a
/// query it is the first of each. Files are taken as they come, for they were searched already.
pub fn ranked(query: &str, items: &[PaletteItem]) -> Vec<usize> {
    let sought = letters(query.trim());
    let is_first_look = sought.is_empty();
    let shown = if is_first_look { SHOWN_AT_FIRST } else { SHOWN };
    let scores: Vec<u32> = items.iter().map(|item| if is_first_look { 1 } else { score(&sought, item) }).collect();
    let group = |group: PaletteGroup| -> Vec<usize> {
        let mut found: Vec<usize> = (0..items.len()).filter(|at| items[*at].group == group).collect();
        if group != PaletteGroup::Files {
            found.retain(|at| scores[*at] > 0);
            found.sort_by_key(|at| std::cmp::Reverse(scores[*at]));
        }
        found.truncate(shown);
        found
    };
    let mut groups: Vec<Vec<usize>> = PaletteGroup::ALL.into_iter().map(group).collect();
    groups.sort_by_key(|group| std::cmp::Reverse(group.iter().map(|at| scores[*at]).max()));
    groups.into_iter().flatten().collect()
}

/// The part of `label` that is `query`, to be marked.
pub(crate) fn marked(label: &str, query: &str) -> Option<std::ops::Range<usize>> {
    let sought = letters(query.trim());
    if sought.is_empty() {
        return None;
    }
    let (at, text): (Vec<usize>, Vec<char>) = folded(label).into_iter().unzip();
    let first = places(&sought, &text).next()?;
    Some(at[first]..at.get(first + sought.len()).copied().unwrap_or(label.len()))
}

/// The entry `step` away from `current` of `count`; after the last comes the first.
pub fn moved(current: usize, step: isize, count: usize) -> usize {
    let count = isize::try_from(count).unwrap_or(isize::MAX);
    let current = isize::try_from(current).unwrap_or(0);
    (current + step).checked_rem_euclid(count).and_then(|at| usize::try_from(at).ok()).unwrap_or(0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn item(group: PaletteGroup, label: &str) -> PaletteItem {
        PaletteItem::new(group, IconName::Message, label)
    }

    fn found(query: &str, items: &[PaletteItem]) -> Vec<String> {
        ranked(query, items).into_iter().map(|at| items[at].label.clone()).collect()
    }

    /// The cases of `search.test.ts` of the released client.
    #[test]
    fn the_better_a_name_fits_the_earlier_it_stands() {
        use PaletteGroup::Chats;
        let chats = ["a b c", "my abc", "xabcx", "abcd", "abc", "other"].map(|label| item(Chats, label));
        assert_eq!(found("abc", &chats), ["abc", "abcd", "my abc", "xabcx", "a b c"]);
        assert_eq!(found("ＡＢＣ", &chats)[0], "abc", "wide letters are the same");
        assert_eq!(found("", &chats).len(), 4, "a few of each before a word is typed");
        let many: Vec<_> = (0..9).map(|at| item(Chats, &format!("plan {at}"))).collect();
        assert_eq!(found("plan", &many), ["plan 0", "plan 1", "plan 2", "plan 3", "plan 4", "plan 5"]);
    }

    #[test]
    fn what_a_thing_is_found_by_beside_its_name_counts_less() {
        let mut section = item(PaletteGroup::Settings, "Appearance");
        section.keywords = vec![String::from("theme")];
        let mut placed = item(PaletteGroup::Settings, "Language");
        placed.place = Some(String::from("Settings › theme"));
        let items = [section, placed, item(PaletteGroup::Settings, "Theme"), item(PaletteGroup::Settings, "Sound")];
        assert_eq!(found("theme", &items), ["Theme", "Appearance", "Language"]);
    }

    /// The group with the best entry comes first; files stay as the engine gave them.
    #[test]
    fn the_group_that_fits_best_stands_first() {
        use PaletteGroup::{Chats, Commands, Files, Settings};
        let items = [
            item(Settings, "a report of settings"),
            item(Chats, "report"),
            item(Files, "z.md"),
            item(Files, "report.md"),
            item(Commands, "Report a problem"),
        ];
        assert_eq!(
            found("report", &items),
            ["report", "z.md", "report.md", "Report a problem", "a report of settings"]
        );
        let first = ["a report of settings", "report", "z.md", "report.md", "Report a problem"];
        assert_eq!(found(" ", &items), first, "without a word they stand in their own order");
    }

    /// The cases of ap#1959: the chat that is called what was typed is the entry Return opens, groups that fit
    /// as well as one another keep their order, and what the engine found counts with its names.
    #[test]
    fn a_chat_called_what_was_typed_comes_first() {
        use PaletteGroup::{Chats, Commands, Extensions, Files, Settings};
        let mut section = item(Settings, "对话");
        section.keywords = vec![String::from("新对话")];
        let items = [section, item(Chats, "新对话"), item(Commands, "新建对话")];
        assert_eq!(found("新对话", &items), ["新对话", "对话", "新建对话"]);
        let tied = [item(Settings, "github"), item(Commands, "git"), item(Extensions, "git")];
        assert_eq!(ranked("git", &tied), [2, 1, 0]);
        let files = [item(Chats, "readme 修订"), item(Files, "readme-old.txt"), item(Files, "README")];
        assert_eq!(found("readme", &files), ["readme-old.txt", "README", "readme 修订"]);
    }

    #[test]
    fn the_first_place_of_the_words_is_marked_whatever_their_size() {
        assert_eq!(marked("看看周报文件夹", "周报"), Some(6..12));
        assert_eq!(marked("Weekly REPORT", "report"), Some(7..13));
        assert_eq!(marked("ＡＢ c", "ab"), Some(0..6));
        assert_eq!((marked("a b c", "abc"), marked("abc", " ")), (None, None));
    }

    #[test]
    fn after_the_last_entry_comes_the_first() {
        assert_eq!([moved(0, 1, 3), moved(2, 1, 3), moved(0, -1, 3), moved(0, 1, 0)], [1, 0, 2, 0]);
    }
}
