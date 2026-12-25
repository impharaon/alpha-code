//! A small reader of JSON, for the data a model writes into an answer. This crate may depend on Rune alone, and
//! Rune hands its own reader out only together with the inspector of its debug builds.

use std::collections::BTreeMap;

/// A value of JSON.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Json {
    Null,
    Bool(bool),
    Number(f64),
    Words(String),
    List(Vec<Json>),
    /// Of two entries with one name the later one counts.
    Map(BTreeMap<String, Json>),
}

/// Where a text stops being JSON: the line, and the letter in it, both from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Fault {
    pub line: usize,
    pub letter: usize,
}

/// How deep lists and maps may lie in one another. What a model wrote must not use up the stack.
const DEEPEST: usize = 64;

impl Json {
    pub fn read(text: &str) -> Result<Json, Fault> {
        let mut reader = Reader { text, at: 0 };
        let value = reader.value(0).ok_or_else(|| reader.fault())?;
        reader.space();
        if reader.at == text.len() { Ok(value) } else { Err(reader.fault()) }
    }

    /// The entry of a map with this name.
    pub fn get(&self, name: &str) -> Option<&Json> {
        let Json::Map(entries) = self else { return None };
        entries.get(name)
    }
}

/// Reads on from `at`. What gives `None` leaves it where the text is not JSON.
struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn fault(&self) -> Fault {
        let before = &self.text[..self.at];
        let line = before.rfind('\n').map_or(0, |end| end + 1);
        Fault { line: before.matches('\n').count() + 1, letter: before[line..].chars().count() + 1 }
    }

    fn space(&mut self) {
        self.at = self.text.len() - self.rest().trim_start_matches([' ', '\t', '\n', '\r']).len();
    }

    /// Whether `sign` comes next. Then it is read.
    fn takes(&mut self, sign: &str) -> bool {
        let is_next = self.rest().starts_with(sign);
        if is_next {
            self.at += sign.len();
        }
        is_next
    }

    /// The same, after white space.
    fn finds(&mut self, sign: &str) -> bool {
        self.space();
        self.takes(sign)
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        self.space();
        if depth > DEEPEST {
            return None;
        }
        if self.takes("{") {
            return self.map(depth + 1);
        }
        if self.takes("[") {
            return self.list(depth + 1);
        }
        if self.takes("\"") {
            return self.words().map(Json::Words);
        }
        let named = [("null", Json::Null), ("true", Json::Bool(true)), ("false", Json::Bool(false))];
        let named = named.into_iter().find(|(name, _)| self.takes(name));
        named.map(|(_, value)| value).or_else(|| self.number())
    }

    fn list(&mut self, depth: usize) -> Option<Json> {
        let mut items = Vec::new();
        if self.finds("]") {
            return Some(Json::List(items));
        }
        loop {
            items.push(self.value(depth)?);
            if self.finds("]") {
                return Some(Json::List(items));
            }
            self.finds(",").then_some(())?;
        }
    }

    fn map(&mut self, depth: usize) -> Option<Json> {
        let mut entries = BTreeMap::new();
        if self.finds("}") {
            return Some(Json::Map(entries));
        }
        loop {
            self.finds("\"").then_some(())?;
            let name = self.words()?;
            self.finds(":").then_some(())?;
            entries.insert(name, self.value(depth)?);
            if self.finds("}") {
                return Some(Json::Map(entries));
            }
            self.finds(",").then_some(())?;
        }
    }

    /// The words after a quote, up to the one that ends them.
    fn words(&mut self) -> Option<String> {
        let mut words = String::new();
        loop {
            let rest = self.rest();
            let plain = rest.find(|letter: char| matches!(letter, '"' | '\\' | '\0'..='\u{1f}')).unwrap_or(rest.len());
            words.push_str(&rest[..plain]);
            self.at += plain;
            if self.takes("\"") {
                return Some(words);
            }
            words.push(self.takes("\\").then(|| self.escaped())??);
        }
    }

    /// The letter a backslash is before.
    fn escaped(&mut self) -> Option<char> {
        let signs = ["\"", "\\", "/", "b", "f", "n", "r", "t"];
        let letters = ['"', '\\', '/', '\u{8}', '\u{c}', '\n', '\r', '\t'];
        if let Some(at) = signs.iter().position(|sign| self.takes(sign)) {
            return Some(letters[at]);
        }
        if !self.rest().starts_with('u') {
            return None;
        }
        let first = self.unit()?;
        let start = self.at;
        if (0xd800..0xdc00).contains(&first) && self.takes("\\") {
            // A letter beyond the first 65 536 is written as two halves.
            match self.unit() {
                Some(second @ 0xdc00..0xe000) => {
                    return char::from_u32(0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00));
                }
                _ => self.at = start,
            }
        }
        Some(char::from_u32(first).unwrap_or(char::REPLACEMENT_CHARACTER))
    }

    /// The number of a letter in four digits, after its `u`.
    fn unit(&mut self) -> Option<u32> {
        let digits = self.rest().strip_prefix('u')?.get(..4)?;
        let is_number = digits.bytes().all(|digit| digit.is_ascii_hexdigit());
        let unit = u32::from_str_radix(digits, 16).ok().filter(|_| is_number)?;
        self.at += 5;
        Some(unit)
    }

    fn number(&mut self) -> Option<Json> {
        let start = self.at;
        self.takes("-");
        // Nothing follows a zero at the beginning but a fraction.
        if !self.takes("0") && !self.digits() {
            return None;
        }
        if self.takes(".") && !self.digits() {
            return None;
        }
        if self.takes("e") || self.takes("E") {
            let _ = self.takes("+") || self.takes("-");
            self.digits().then_some(())?;
        }
        self.text[start..self.at].parse().ok().map(Json::Number)
    }

    /// Whether there was a digit. All that come next are read.
    fn digits(&mut self) -> bool {
        let start = self.at;
        self.at = self.text.len() - self.rest().trim_start_matches(|letter: char| letter.is_ascii_digit()).len();
        self.at > start
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn words(words: &str) -> Json {
        Json::Words(words.to_owned())
    }

    #[test]
    fn values_are_read_as_they_were_written() {
        let text = " { \"a\" : [1, -2.5e1, 0, true, false, null], \"b\": {}, \"c\": [], \"a\": \"后面的算\" }\n";
        let value = Json::read(text).unwrap();
        assert_eq!(value.get("a"), Some(&words("后面的算")));
        assert_eq!((value.get("b"), value.get("d")), (Some(&Json::Map(BTreeMap::new())), None));
        let numbers = [Json::Number(1.0), Json::Number(-25.0), Json::Number(0.0)];
        let named = [Json::Bool(true), Json::Bool(false), Json::Null];
        assert_eq!(Json::read("[1, -2.5e1, 0, true, false, null]"), Ok(Json::List([numbers, named].concat())));
    }

    #[test]
    fn letters_behind_a_backslash_are_what_they_stand_for() {
        assert_eq!(Json::read(r#""\"\\\/\b\f\n\r\t""#), Ok(words("\"\\/\u{8}\u{c}\n\r\t")));
        assert_eq!(Json::read(r#""\u6863\ud83d\ude00\ud83d!""#), Ok(words("档\u{1f600}\u{fffd}!")));
        assert_eq!(Json::read(r#""\ud83d\u6863""#), Ok(words("\u{fffd}档")));
    }

    /// What the released client refuses as well (`JSON.parse` of its Chromium).
    #[test]
    fn what_is_no_json_is_refused_where_it_begins() {
        let at = |text: &str| Json::read(text).map_err(|fault| (fault.line, fault.letter));
        for (text, letter) in [
            ("", 1),
            ("{", 2),
            ("[1,]", 4),
            ("{\"a\":1,}", 8),
            ("'a'", 1),
            ("01", 2),
            ("1.", 3),
            ("1e+", 4),
            ("-", 2),
            ("nul", 1),
            ("[1] x", 5),
            ("\"\\x\"", 3),
            ("\"\\u12g4\"", 3),
            ("\"没有结尾", 6),
            ("{\"a\" 1}", 6),
            ("[1 2]", 4),
        ] {
            assert_eq!(at(text), Err((1, letter)), "{text}");
        }
        assert_eq!(at("[\"一\",\n \"二\n\"]"), Err((2, 4)), "a line may not end in words");
        // As deep as a model can write it: refused, and the stack is not used up.
        assert_eq!(at(&"[".repeat(60_000)), Err((1, DEEPEST + 2)));
        assert_eq!(at(&("[".repeat(60) + &"]".repeat(60))).map(|_| ()), Ok(()));
    }
}
