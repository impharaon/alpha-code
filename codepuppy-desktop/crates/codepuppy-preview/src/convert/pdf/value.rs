//! The values a PDF is written in (ISO 32000-1, 7.3), which its content streams and character maps
//! share.

use std::collections::BTreeMap;
use std::rc::Rc;

pub(super) type Map = BTreeMap<String, Value>;

/// Values one inside the other, and values in one value: more than any real document nests or
/// lists, and little enough to hold.
const MAX_DEPTH: usize = 64;
const MAX_VALUES: usize = 200_000;

#[derive(Clone, Debug)]
pub(super) enum Value {
    Number(f64),
    Name(String),
    Bytes(Vec<u8>),
    List(Rc<Vec<Value>>),
    Map(Rc<Map>),
    /// The object with this number.
    Reference(u32),
    /// An operator, a keyword, or a bracket that closes nothing.
    Word(String),
}

impl Value {
    pub(super) fn number(&self) -> Option<f64> {
        if let Self::Number(number) = self { Some(*number) } else { None }
    }

    pub(super) fn name(&self) -> Option<&str> {
        if let Self::Name(name) = self { Some(name) } else { None }
    }

    /// A whole number that counts or names something.
    pub(super) fn whole(&self) -> Option<u32> {
        // A cast that does not fit saturates, and then differs from the number.
        self.number()
            .map(|number| (number, number as u32))
            .filter(|(number, whole)| f64::from(*whole) == *number)
            .map(|(_, whole)| whole)
    }
}

/// Where `sought` starts in `bytes`.
pub(super) fn find(bytes: &[u8], sought: &[u8]) -> Option<usize> {
    bytes.windows(sought.len()).position(|window| window == sought)
}

fn is_delimiter(byte: u8) -> bool {
    matches!(byte, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

fn is_space(byte: u8) -> bool {
    matches!(byte, 0 | b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

fn hex(digit: u8) -> Option<u8> {
    char::from(digit).to_digit(16).and_then(|digit| u8::try_from(digit).ok())
}

/// Reads one value after another.
pub(super) struct Reader<'a> {
    bytes: &'a [u8],
    pub(super) at: usize,
    /// How many values were read, those inside others included.
    pub(super) values: usize,
}

impl<'a> Reader<'a> {
    pub(super) fn new(bytes: &'a [u8], at: usize) -> Self {
        Self { bytes, at, values: 0 }
    }

    fn rest(&self) -> &'a [u8] {
        self.bytes.get(self.at..).unwrap_or_default()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.at += 1;
        Some(byte)
    }

    fn take_while(&mut self, belongs: impl Fn(u8) -> bool) -> &'a [u8] {
        let rest = self.rest();
        let length = rest.iter().position(|byte| !belongs(*byte)).unwrap_or(rest.len());
        self.at += length;
        rest.get(..length).unwrap_or_default()
    }

    /// Passes over white space and comments.
    fn space(&mut self) {
        loop {
            self.take_while(is_space);
            if self.peek() != Some(b'%') {
                return;
            }
            self.take_while(|byte| !matches!(byte, b'\n' | b'\r'));
        }
    }

    /// Whether nothing is left to read.
    pub(super) fn is_done(&mut self) -> bool {
        self.space();
        self.rest().is_empty()
    }

    /// The next value; `None` at the end, or where the bytes make no value.
    pub(super) fn value(&mut self) -> Option<Value> {
        self.nested(self.values + MAX_VALUES, MAX_DEPTH)
    }

    /// A value that ends before `last` values were read.
    fn nested(&mut self, last: usize, depth: usize) -> Option<Value> {
        let depth = depth.checked_sub(1)?;
        if self.values >= last {
            return None;
        }
        self.values += 1;
        self.space();
        match self.peek()? {
            b'/' => {
                self.at += 1;
                Some(Value::Name(self.name()))
            }
            b'(' => {
                self.at += 1;
                Some(Value::Bytes(self.text()))
            }
            b'<' if self.rest().starts_with(b"<<") => {
                self.at += 2;
                let mut map = Map::new();
                loop {
                    self.space();
                    if self.rest().starts_with(b">>") {
                        self.at += 2;
                        return Some(Value::Map(Rc::new(map)));
                    }
                    let Value::Name(key) = self.nested(last, depth)? else { return None };
                    map.insert(key, self.nested(last, depth)?);
                }
            }
            b'<' => {
                self.at += 1;
                let digits = self.take_while(|byte| byte != b'>');
                self.at += 1;
                let digits: Vec<u8> = digits.iter().filter_map(|digit| hex(*digit)).collect();
                let byte = |pair: &[u8]| pair.iter().chain(&[0]).take(2).fold(0, |byte, digit| byte << 4 | digit);
                Some(Value::Bytes(digits.chunks(2).map(byte).collect()))
            }
            b'[' => {
                self.at += 1;
                let mut list = Vec::new();
                loop {
                    self.space();
                    if self.peek() == Some(b']') {
                        self.at += 1;
                        return Some(Value::List(Rc::new(list)));
                    }
                    list.push(self.nested(last, depth)?);
                }
            }
            b'+' | b'-' | b'.' | b'0'..=b'9' => Some(self.number()),
            byte if is_delimiter(byte) => {
                self.at += 1;
                Some(Value::Word(char::from(byte).to_string()))
            }
            _ => {
                let word = self.take_while(|byte| !is_space(byte) && !is_delimiter(byte));
                Some(Value::Word(String::from_utf8_lossy(word).into_owned()))
            }
        }
    }

    fn name(&mut self) -> String {
        let written = self.take_while(|byte| !is_space(byte) && !is_delimiter(byte));
        let mut name = Vec::with_capacity(written.len());
        let mut rest = written;
        while let Some((byte, after)) = rest.split_first() {
            let code = after.first_chunk().and_then(|[high, low]| Some(hex(*high)? << 4 | hex(*low)?));
            let (byte, after) = match code.filter(|_| *byte == b'#') {
                Some(code) => (code, after.get(2..).unwrap_or_default()),
                None => (*byte, after),
            };
            name.push(byte);
            rest = after;
        }
        String::from_utf8_lossy(&name).into_owned()
    }

    /// The string whose opening parenthesis was just read.
    fn text(&mut self) -> Vec<u8> {
        let (mut text, mut open) = (Vec::new(), 1);
        while let Some(byte) = self.next() {
            match byte {
                b'(' => open += 1,
                b')' => open -= 1,
                b'\\' => {
                    match self.next() {
                        Some(b'n') => text.push(b'\n'),
                        Some(b'r') => text.push(b'\r'),
                        Some(b't') => text.push(b'\t'),
                        Some(b'b') => text.push(8),
                        Some(b'f') => text.push(0x0c),
                        // The line goes on.
                        Some(b'\r') if self.peek() == Some(b'\n') => self.at += 1,
                        Some(b'\r' | b'\n') | None => {}
                        Some(digit @ b'0'..=b'7') => {
                            let mut code = digit - b'0';
                            for _ in 0..2 {
                                let Some(digit @ b'0'..=b'7') = self.peek() else { break };
                                self.at += 1;
                                code = code << 3 | (digit - b'0');
                            }
                            text.push(code);
                        }
                        Some(byte) => text.push(byte),
                    }
                    continue;
                }
                _ => {}
            }
            if open == 0 {
                break;
            }
            text.push(byte);
        }
        text
    }

    fn digits(&mut self) -> Option<&'a str> {
        std::str::from_utf8(self.take_while(|byte| byte.is_ascii_digit())).ok().filter(|digits| !digits.is_empty())
    }

    /// A number, or the reference `number generation R` it starts.
    fn number(&mut self) -> Value {
        let written = self.take_while(|byte| matches!(byte, b'+' | b'-' | b'.' | b'0'..=b'9'));
        let written = std::str::from_utf8(written).unwrap_or_default();
        if let Ok(object) = written.parse() {
            let after = self.at;
            self.space();
            let generation = self.digits();
            self.space();
            if generation.is_some()
                && self.next() == Some(b'R')
                && self.peek().is_none_or(|byte| is_space(byte) || is_delimiter(byte))
            {
                return Value::Reference(object);
            }
            self.at = after;
        }
        Value::Number(written.parse().unwrap_or_default())
    }

    /// The bytes of the stream whose dictionary `map` was just read. Its end is the marker; the
    /// recorded length only tells a marker from the same letters inside.
    pub(super) fn stream(&mut self, map: &Map) -> Option<&'a [u8]> {
        self.space();
        let rest = self.rest().strip_prefix(b"stream")?;
        let rest = rest.strip_prefix(b"\r").unwrap_or(rest);
        let rest = rest.strip_prefix(b"\n").unwrap_or(rest);
        let recorded = map.get("Length").and_then(Value::whole).and_then(|length| usize::try_from(length).ok());
        let is_end =
            |end: &usize| rest.get(*end..).is_some_and(|after| after.trim_ascii_start().starts_with(b"endstream"));
        let end = recorded.filter(is_end).or_else(|| find(rest, b"endstream"));
        // Without its end a stream takes the rest of the file.
        let end = end.unwrap_or(rest.len());
        self.at = self.bytes.len() - rest.len() + end;
        rest.get(..end)
    }

    /// Passes over the data of an inline image.
    pub(super) fn skip_image(&mut self) {
        let end =
            |window: &[u8]| matches!(window, [before, b'E', b'I', after] if is_space(*before) && is_space(*after));
        let rest = self.rest();
        self.at += rest.windows(4).position(end).map_or(rest.len(), |position| position + 3);
    }
}
