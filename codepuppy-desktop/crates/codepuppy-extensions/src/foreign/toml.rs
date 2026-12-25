//! Minimal TOML 1.0 parser for Codex configuration (`config.toml`) and custom agent files
//! (`agents/*.toml`). Pure, zero external dependencies, never panics on malformed input.

use std::collections::{BTreeMap, BTreeSet};

/// A parsed TOML value.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TomlValue {
    String(String),
    Integer(i64),
    Float(f64),
    Bool(bool),
    Datetime(String),
    Array(Vec<TomlValue>),
    Table(BTreeMap<String, TomlValue>),
}

impl TomlValue {
    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text.as_str()),
            _ => None,
        }
    }

    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    pub(crate) fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Integer(whole) =>
            {
                #[allow(clippy::cast_precision_loss)]
                Some(*whole as f64)
            }
            Self::Float(value) if value.is_finite() => Some(*value),
            _ => None,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&[TomlValue]> {
        match self {
            Self::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    pub(crate) fn as_table(&self) -> Option<&BTreeMap<String, TomlValue>> {
        match self {
            Self::Table(table) => Some(table),
            _ => None,
        }
    }
}

/// Syntax or structural error while parsing TOML.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TomlError {
    pub line: usize,
    pub message: &'static str,
}

/// Parses a TOML document into its root table.
pub(crate) fn parse(input: &str) -> Result<BTreeMap<String, TomlValue>, TomlError> {
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut parser = Parser { bytes: text.as_bytes(), text, pos: 0, line: 1 };
    let mut root = BTreeMap::new();
    let mut current_path: Vec<String> = Vec::new();
    let mut defined_tables: BTreeSet<Vec<String>> = BTreeSet::new();
    let mut inline_tables: BTreeSet<Vec<String>> = BTreeSet::new();
    let mut dotted_defined: BTreeSet<Vec<String>> = BTreeSet::new();
    let mut array_tables: BTreeSet<Vec<String>> = BTreeSet::new();

    loop {
        parser.skip_ws_and_comments();
        if parser.is_eof() {
            break;
        }
        if parser.peek() == Some(b'[') {
            let is_array = parser.peek_at(1) == Some(b'[');
            parser.advance(if is_array { 2 } else { 1 });
            parser.skip_inline_ws();
            let path = parser.parse_key_path()?;
            parser.skip_inline_ws();
            if is_array {
                if parser.peek() != Some(b']') || parser.peek_at(1) != Some(b']') {
                    return Err(parser.err("unclosed array table header"));
                }
                parser.advance(2);
            } else {
                if parser.peek() != Some(b']') {
                    return Err(parser.err("unclosed table header"));
                }
                parser.advance(1);
            }
            parser.expect_line_end()?;
            if is_array {
                if defined_tables.contains(&path) || inline_tables.contains(&path) || dotted_defined.contains(&path) {
                    return Err(parser.err("cannot redefine table as array of tables"));
                }
                ensure_array_table(&mut root, &path, &inline_tables, parser.line)?;
                array_tables.insert(path.clone());
                // Reset child tracking below the newly appended array table element.
                defined_tables.retain(|existing| !is_strict_prefix(&path, existing));
                dotted_defined.retain(|existing| !is_strict_prefix(&path, existing));
                inline_tables.retain(|existing| !is_strict_prefix(&path, existing));
            } else {
                if !defined_tables.insert(path.clone())
                    || inline_tables.contains(&path)
                    || dotted_defined.contains(&path)
                    || array_tables.contains(&path)
                {
                    return Err(parser.err("duplicate table definition"));
                }
                ensure_table_path(&mut root, &path, &inline_tables, parser.line)?;
            }
            current_path = path;
            continue;
        }

        let key_path = parser.parse_key_path()?;
        parser.skip_inline_ws();
        if parser.peek() != Some(b'=') {
            return Err(parser.err("expected '=' after key"));
        }
        parser.advance(1);
        parser.skip_inline_ws();
        let value = parser.parse_value()?;
        parser.expect_line_end()?;

        let mut full_path = current_path.clone();
        full_path.extend(key_path.iter().cloned());
        if key_path.len() > 1 {
            // Intermediate segments created by dotted keys cannot later be reopened as `[table]`.
            let mut prefix = current_path.clone();
            for segment in &key_path[..key_path.len() - 1] {
                prefix.push(segment.clone());
                if inline_tables.contains(&prefix) || array_tables.contains(&prefix) {
                    return Err(parser.err("cannot extend closed table"));
                }
                dotted_defined.insert(prefix.clone());
            }
        }
        if matches!(value, TomlValue::Table(_)) {
            inline_tables.insert(full_path);
        }
        let target = navigate_current_table(&mut root, &current_path, parser.line)?;
        insert_dotted(target, &key_path, value, parser.line)?;
    }

    Ok(root)
}

fn is_strict_prefix(prefix: &[String], candidate: &[String]) -> bool {
    candidate.len() > prefix.len() && candidate.starts_with(prefix)
}

fn navigate_current_table<'a>(
    mut table: &'a mut BTreeMap<String, TomlValue>,
    path: &[String],
    line: usize,
) -> Result<&'a mut BTreeMap<String, TomlValue>, TomlError> {
    for segment in path {
        let entry = table.get_mut(segment).ok_or(TomlError { line, message: "missing parent table" })?;
        table = match entry {
            TomlValue::Table(child) => child,
            TomlValue::Array(items) => match items.last_mut() {
                Some(TomlValue::Table(child)) => child,
                _ => return Err(TomlError { line, message: "expected table array element" }),
            },
            _ => return Err(TomlError { line, message: "key is not a table" }),
        };
    }
    Ok(table)
}

fn ensure_table_path(
    root: &mut BTreeMap<String, TomlValue>,
    path: &[String],
    inline_tables: &BTreeSet<Vec<String>>,
    line: usize,
) -> Result<(), TomlError> {
    let mut table = root;
    let mut seen = Vec::with_capacity(path.len());
    for segment in path {
        seen.push(segment.clone());
        if inline_tables.contains(&seen) {
            return Err(TomlError { line, message: "cannot extend inline table" });
        }
        let entry = table.entry(segment.clone()).or_insert_with(|| TomlValue::Table(BTreeMap::new()));
        table = match entry {
            TomlValue::Table(child) => child,
            TomlValue::Array(items) => match items.last_mut() {
                Some(TomlValue::Table(child)) => child,
                _ => return Err(TomlError { line, message: "expected array of tables" }),
            },
            _ => return Err(TomlError { line, message: "cannot redefine non-table as table" }),
        };
    }
    Ok(())
}

fn ensure_array_table(
    root: &mut BTreeMap<String, TomlValue>,
    path: &[String],
    inline_tables: &BTreeSet<Vec<String>>,
    line: usize,
) -> Result<(), TomlError> {
    let Some((last, parents)) = path.split_last() else {
        return Err(TomlError { line, message: "empty table header" });
    };
    let mut table = root;
    let mut seen = Vec::with_capacity(path.len());
    for segment in parents {
        seen.push(segment.clone());
        if inline_tables.contains(&seen) {
            return Err(TomlError { line, message: "cannot extend inline table" });
        }
        let entry = table.entry(segment.clone()).or_insert_with(|| TomlValue::Table(BTreeMap::new()));
        table = match entry {
            TomlValue::Table(child) => child,
            TomlValue::Array(items) => match items.last_mut() {
                Some(TomlValue::Table(child)) => child,
                _ => return Err(TomlError { line, message: "expected array of tables" }),
            },
            _ => return Err(TomlError { line, message: "cannot redefine non-table as table" }),
        };
    }
    let entry = table.entry(last.clone()).or_insert_with(|| TomlValue::Array(Vec::new()));
    match entry {
        TomlValue::Array(items) => {
            items.push(TomlValue::Table(BTreeMap::new()));
            Ok(())
        }
        _ => Err(TomlError { line, message: "cannot redefine non-array as array of tables" }),
    }
}

fn insert_dotted(
    mut table: &mut BTreeMap<String, TomlValue>,
    path: &[String],
    value: TomlValue,
    line: usize,
) -> Result<(), TomlError> {
    let Some((last, parents)) = path.split_last() else {
        return Err(TomlError { line, message: "empty key" });
    };
    for segment in parents {
        let entry = table.entry(segment.clone()).or_insert_with(|| TomlValue::Table(BTreeMap::new()));
        table = match entry {
            TomlValue::Table(child) => child,
            _ => return Err(TomlError { line, message: "dotted key conflicts with scalar" }),
        };
    }
    if table.insert(last.clone(), value).is_some() {
        return Err(TomlError { line, message: "duplicate key" });
    }
    Ok(())
}

struct Parser<'a> {
    bytes: &'a [u8],
    text: &'a str,
    pos: usize,
    line: usize,
}

impl<'a> Parser<'a> {
    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos.saturating_add(offset)).copied()
    }

    fn rest(&self) -> &'a str {
        self.text.get(self.pos..).unwrap_or_default()
    }

    fn advance(&mut self, count: usize) {
        let end = self.pos.saturating_add(count).min(self.bytes.len());
        if let Some(slice) = self.bytes.get(self.pos..end) {
            self.line += slice.iter().filter(|&&b| b == b'\n').count();
        }
        self.pos = end;
    }

    fn err(&self, message: &'static str) -> TomlError {
        TomlError { line: self.line, message }
    }

    fn skip_inline_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.pos += 1;
        }
    }

    fn skip_comment(&mut self) {
        if self.peek() == Some(b'#') {
            while let Some(byte) = self.peek() {
                if byte == b'\n' {
                    break;
                }
                self.pos += 1;
            }
        }
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r') => self.pos += 1,
                Some(b'\n') => {
                    self.pos += 1;
                    self.line += 1;
                }
                Some(b'#') => self.skip_comment(),
                _ => break,
            }
        }
    }

    fn expect_line_end(&mut self) -> Result<(), TomlError> {
        self.skip_inline_ws();
        self.skip_comment();
        match self.peek() {
            None => Ok(()),
            Some(b'\n') => {
                self.pos += 1;
                self.line += 1;
                Ok(())
            }
            Some(b'\r') if self.peek_at(1) == Some(b'\n') => {
                self.pos += 2;
                self.line += 1;
                Ok(())
            }
            _ => Err(self.err("unexpected trailing content on line")),
        }
    }

    fn parse_key_path(&mut self) -> Result<Vec<String>, TomlError> {
        let mut parts = vec![self.parse_simple_key()?];
        loop {
            self.skip_inline_ws();
            if self.peek() != Some(b'.') {
                break;
            }
            self.pos += 1;
            self.skip_inline_ws();
            parts.push(self.parse_simple_key()?);
        }
        Ok(parts)
    }

    fn parse_simple_key(&mut self) -> Result<String, TomlError> {
        match self.peek() {
            Some(b'"') => self.parse_basic_string(),
            Some(b'\'') => self.parse_literal_string(),
            Some(byte) if is_bare_key_byte(byte) => {
                let start = self.pos;
                while self.peek().is_some_and(is_bare_key_byte) {
                    self.pos += 1;
                }
                Ok(self.text.get(start..self.pos).unwrap_or_default().to_owned())
            }
            _ => Err(self.err("expected key")),
        }
    }

    fn parse_value(&mut self) -> Result<TomlValue, TomlError> {
        match self.peek() {
            Some(b'"') if self.rest().starts_with("\"\"\"") => {
                self.parse_multiline_basic_string().map(TomlValue::String)
            }
            Some(b'"') => self.parse_basic_string().map(TomlValue::String),
            Some(b'\'') if self.rest().starts_with("'''") => {
                self.parse_multiline_literal_string().map(TomlValue::String)
            }
            Some(b'\'') => self.parse_literal_string().map(TomlValue::String),
            Some(b'[') => self.parse_array(),
            Some(b'{') => self.parse_inline_table(),
            Some(_) => self.parse_scalar(),
            None => Err(self.err("expected value")),
        }
    }

    fn parse_basic_string(&mut self) -> Result<String, TomlError> {
        if self.peek() != Some(b'"') {
            return Err(self.err("expected opening quote"));
        }
        self.pos += 1;
        let mut out = String::new();
        while !self.is_eof() {
            let Some(ch) = self.rest().chars().next() else {
                return Err(self.err("unterminated basic string"));
            };
            match ch {
                '"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                '\n' | '\r' => return Err(self.err("newline inside single-line basic string")),
                '\\' => {
                    self.pos += 1;
                    out.push(self.parse_escape()?);
                }
                c if is_illegal_control(c) => return Err(self.err("control character in basic string")),
                c => {
                    self.pos += c.len_utf8();
                    out.push(c);
                }
            }
        }
        Err(self.err("unterminated basic string"))
    }

    fn parse_multiline_basic_string(&mut self) -> Result<String, TomlError> {
        self.advance(3);
        if self.peek() == Some(b'\n') {
            self.advance(1);
        } else if self.peek() == Some(b'\r') && self.peek_at(1) == Some(b'\n') {
            self.advance(2);
        }
        let mut out = String::new();
        while !self.is_eof() {
            if self.rest().starts_with("\"\"\"") {
                let quotes = self.rest().bytes().take_while(|&b| b == b'"').count();
                if quotes > 5 {
                    return Err(self.err("too many consecutive quotes in multiline basic string"));
                }
                let extra = quotes.saturating_sub(3);
                for _ in 0..extra {
                    out.push('"');
                }
                self.advance(quotes);
                return Ok(out);
            }
            let Some(ch) = self.rest().chars().next() else {
                return Err(self.err("unterminated multiline basic string"));
            };
            match ch {
                '\\' => {
                    self.pos += 1;
                    // Line-ending backslash trims trailing horizontal whitespace, newline, and leading whitespace.
                    let saved = self.pos;
                    while matches!(self.peek(), Some(b' ' | b'\t')) {
                        self.pos += 1;
                    }
                    if matches!(self.peek(), Some(b'\n'))
                        || (self.peek() == Some(b'\r') && self.peek_at(1) == Some(b'\n'))
                    {
                        while let Some(byte) = self.peek() {
                            match byte {
                                b' ' | b'\t' | b'\r' => self.pos += 1,
                                b'\n' => {
                                    self.pos += 1;
                                    self.line += 1;
                                }
                                _ => break,
                            }
                        }
                    } else {
                        self.pos = saved;
                        out.push(self.parse_escape()?);
                    }
                }
                '\n' => {
                    self.pos += 1;
                    self.line += 1;
                    out.push('\n');
                }
                '\r' if self.peek_at(1) == Some(b'\n') => {
                    self.pos += 2;
                    self.line += 1;
                    out.push('\n');
                }
                c if is_illegal_control(c) => return Err(self.err("control character in multiline basic string")),
                c => {
                    self.pos += c.len_utf8();
                    out.push(c);
                }
            }
        }
        Err(self.err("unterminated multiline basic string"))
    }

    fn parse_literal_string(&mut self) -> Result<String, TomlError> {
        if self.peek() != Some(b'\'') {
            return Err(self.err("expected opening single quote"));
        }
        self.pos += 1;
        let start = self.pos;
        while !self.is_eof() {
            let Some(ch) = self.rest().chars().next() else {
                return Err(self.err("unterminated literal string"));
            };
            match ch {
                '\'' => {
                    let result = self.text.get(start..self.pos).unwrap_or_default().to_owned();
                    self.pos += 1;
                    return Ok(result);
                }
                '\n' | '\r' => return Err(self.err("newline inside single-line literal string")),
                c if is_illegal_control(c) => return Err(self.err("control character in literal string")),
                c => self.pos += c.len_utf8(),
            }
        }
        Err(self.err("unterminated literal string"))
    }

    fn parse_multiline_literal_string(&mut self) -> Result<String, TomlError> {
        self.advance(3);
        if self.peek() == Some(b'\n') {
            self.advance(1);
        } else if self.peek() == Some(b'\r') && self.peek_at(1) == Some(b'\n') {
            self.advance(2);
        }
        let mut out = String::new();
        while !self.is_eof() {
            if self.rest().starts_with("'''") {
                let quotes = self.rest().bytes().take_while(|&b| b == b'\'').count();
                if quotes > 5 {
                    return Err(self.err("too many consecutive quotes in multiline literal string"));
                }
                let extra = quotes.saturating_sub(3);
                for _ in 0..extra {
                    out.push('\'');
                }
                self.advance(quotes);
                return Ok(out);
            }
            let Some(ch) = self.rest().chars().next() else {
                return Err(self.err("unterminated multiline literal string"));
            };
            match ch {
                '\n' => {
                    self.pos += 1;
                    self.line += 1;
                    out.push('\n');
                }
                '\r' if self.peek_at(1) == Some(b'\n') => {
                    self.pos += 2;
                    self.line += 1;
                    out.push('\n');
                }
                c if is_illegal_control(c) => return Err(self.err("control character in multiline literal string")),
                c => {
                    self.pos += c.len_utf8();
                    out.push(c);
                }
            }
        }
        Err(self.err("unterminated multiline literal string"))
    }

    fn parse_escape(&mut self) -> Result<char, TomlError> {
        let Some(byte) = self.peek() else {
            return Err(self.err("unterminated escape sequence"));
        };
        self.pos += 1;
        match byte {
            b'b' => Ok('\u{0008}'),
            b't' => Ok('\t'),
            b'n' => Ok('\n'),
            b'f' => Ok('\u{000c}'),
            b'r' => Ok('\r'),
            b'"' => Ok('"'),
            b'\\' => Ok('\\'),
            b'u' => self.parse_unicode_escape(4),
            b'U' => self.parse_unicode_escape(8),
            _ => Err(self.err("unknown escape sequence")),
        }
    }

    fn parse_unicode_escape(&mut self, digits: usize) -> Result<char, TomlError> {
        let hex = self.rest().get(..digits).ok_or_else(|| self.err("truncated unicode escape"))?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(self.err("invalid unicode escape"));
        }
        let code = u32::from_str_radix(hex, 16).map_err(|_| self.err("invalid unicode escape"))?;
        let ch = char::from_u32(code).ok_or_else(|| self.err("invalid unicode scalar"))?;
        self.pos += digits;
        Ok(ch)
    }

    fn parse_array(&mut self) -> Result<TomlValue, TomlError> {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_ws_and_comments();
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Ok(TomlValue::Array(items));
            }
            if self.is_eof() {
                return Err(self.err("unterminated array"));
            }
            items.push(self.parse_value()?);
            self.skip_ws_and_comments();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(TomlValue::Array(items));
                }
                _ => return Err(self.err("expected ',' or ']' in array")),
            }
        }
    }

    fn parse_inline_table(&mut self) -> Result<TomlValue, TomlError> {
        self.pos += 1;
        let mut table = BTreeMap::new();
        loop {
            self.skip_ws_and_comments();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                return Ok(TomlValue::Table(table));
            }
            if self.is_eof() {
                return Err(self.err("unterminated inline table"));
            }
            let key_path = self.parse_key_path()?;
            self.skip_inline_ws();
            if self.peek() != Some(b'=') {
                return Err(self.err("expected '=' in inline table"));
            }
            self.pos += 1;
            self.skip_inline_ws();
            let value = self.parse_value()?;
            insert_dotted(&mut table, &key_path, value, self.line)?;
            self.skip_ws_and_comments();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(TomlValue::Table(table));
                }
                _ => return Err(self.err("expected ',' or '}' in inline table")),
            }
        }
    }

    fn parse_scalar(&mut self) -> Result<TomlValue, TomlError> {
        let start = self.pos;
        while let Some(byte) = self.peek() {
            if matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | b',' | b'#' | b']' | b'}') {
                break;
            }
            self.pos += 1;
        }
        let token = self.text.get(start..self.pos).unwrap_or_default();
        if token.is_empty() {
            return Err(self.err("expected value"));
        }
        match token {
            "true" => return Ok(TomlValue::Bool(true)),
            "false" => return Ok(TomlValue::Bool(false)),
            "inf" | "+inf" => return Ok(TomlValue::Float(f64::INFINITY)),
            "-inf" => return Ok(TomlValue::Float(f64::NEG_INFINITY)),
            "nan" | "+nan" | "-nan" => return Ok(TomlValue::Float(f64::NAN)),
            _ => {}
        }
        // RFC 3339 date/time with optional space-separated time part (TOML local/offset datetime).
        if looks_like_date(token) {
            let mut full = token.to_owned();
            if self.peek() == Some(b' ') {
                let saved = self.pos;
                self.pos += 1;
                let time_start = self.pos;
                while let Some(byte) = self.peek() {
                    if matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | b',' | b'#' | b']' | b'}') {
                        break;
                    }
                    self.pos += 1;
                }
                let time_token = self.text.get(time_start..self.pos).unwrap_or_default();
                if looks_like_time(time_token) {
                    full.push(' ');
                    full.push_str(time_token);
                } else {
                    self.pos = saved;
                }
            }
            return Ok(TomlValue::Datetime(full));
        }
        if looks_like_time(token) {
            return Ok(TomlValue::Datetime(token.to_owned()));
        }
        if let Some(value) = parse_prefixed_int(token) {
            return Ok(TomlValue::Integer(value));
        }
        if token.contains(['.', 'e', 'E']) {
            if let Some(value) = parse_decimal_float(token) {
                return Ok(TomlValue::Float(value));
            }
            return Err(self.err("invalid float literal"));
        }
        if let Some(value) = parse_decimal_int(token) {
            return Ok(TomlValue::Integer(value));
        }
        Err(self.err("invalid scalar value"))
    }
}

fn is_bare_key_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn is_illegal_control(ch: char) -> bool {
    matches!(ch, '\u{0000}'..='\u{0008}' | '\u{000b}'..='\u{001f}' | '\u{007f}')
}

fn looks_like_date(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() >= 10
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit)
        && (bytes.len() == 10 || matches!(bytes[10], b'T' | b't'))
}

fn looks_like_time(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() >= 8
        && bytes[0..2].iter().all(u8::is_ascii_digit)
        && bytes[2] == b':'
        && bytes[3..5].iter().all(u8::is_ascii_digit)
        && bytes[5] == b':'
        && bytes[6..8].iter().all(u8::is_ascii_digit)
}

fn strip_underscores(digits: &str, valid: fn(u8) -> bool) -> Option<String> {
    let bytes = digits.as_bytes();
    if bytes.is_empty() || bytes.first() == Some(&b'_') || bytes.last() == Some(&b'_') {
        return None;
    }
    let mut out = String::with_capacity(digits.len());
    let mut prev_underscore = false;
    for &byte in bytes {
        if byte == b'_' {
            if prev_underscore {
                return None;
            }
            prev_underscore = true;
        } else if valid(byte) {
            prev_underscore = false;
            out.push(char::from(byte));
        } else {
            return None;
        }
    }
    Some(out)
}

fn parse_prefixed_int(token: &str) -> Option<i64> {
    let (radix, rest, valid): (u32, &str, fn(u8) -> bool) = if let Some(rest) = token.strip_prefix("0x") {
        (16, rest, |b| b.is_ascii_hexdigit())
    } else if let Some(rest) = token.strip_prefix("0o") {
        (8, rest, |b| matches!(b, b'0'..=b'7'))
    } else {
        let rest = token.strip_prefix("0b")?;
        (2, rest, |b| matches!(b, b'0' | b'1'))
    };
    let clean = strip_underscores(rest, valid)?;
    i64::from_str_radix(&clean, radix).ok()
}

fn parse_decimal_int(token: &str) -> Option<i64> {
    let (sign, rest) = match token.as_bytes().first() {
        Some(b'+') => ("", token.get(1..)?),
        Some(b'-') => ("-", token.get(1..)?),
        _ => ("", token),
    };
    let clean = strip_underscores(rest, |b| b.is_ascii_digit())?;
    if clean.len() > 1 && clean.starts_with('0') {
        return None;
    }
    format!("{sign}{clean}").parse::<i64>().ok()
}

fn parse_decimal_float(token: &str) -> Option<f64> {
    let (sign, rest) = match token.as_bytes().first() {
        Some(b'+') => ("", token.get(1..)?),
        Some(b'-') => ("-", token.get(1..)?),
        _ => ("", token),
    };
    let (mantissa, exp) = match rest.find(['e', 'E']) {
        Some(at) => (rest.get(..at)?, Some(rest.get(at + 1..)?)),
        None => (rest, None),
    };
    let clean_mantissa = match mantissa.split_once('.') {
        Some((int_part, frac_part)) => {
            let clean_int = strip_underscores(int_part, |b| b.is_ascii_digit())?;
            if clean_int.len() > 1 && clean_int.starts_with('0') {
                return None;
            }
            let clean_frac = strip_underscores(frac_part, |b| b.is_ascii_digit())?;
            format!("{clean_int}.{clean_frac}")
        }
        None => {
            let clean_int = strip_underscores(mantissa, |b| b.is_ascii_digit())?;
            if clean_int.len() > 1 && clean_int.starts_with('0') {
                return None;
            }
            clean_int
        }
    };
    let full = match exp {
        Some(exp) => {
            let (exp_sign, exp_digits) = match exp.as_bytes().first() {
                Some(b'+') => ("+", exp.get(1..)?),
                Some(b'-') => ("-", exp.get(1..)?),
                _ => ("", exp),
            };
            let clean_exp = strip_underscores(exp_digits, |b| b.is_ascii_digit())?;
            format!("{sign}{clean_mantissa}e{exp_sign}{clean_exp}")
        }
        None => format!("{sign}{clean_mantissa}"),
    };
    full.parse::<f64>().ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn parses_codex_config_tables_inline_tables_multiline_strings_and_arrays() {
        let doc = r#"
model = "gpt-5.4"
created_at = 2026-12-25T04:00:00Z

[projects."/work/my-app"]
trust_level = "trusted"

[mcp_servers.docs]
url = "https://developers.openai.com/mcp"
bearer_token_env_var = "DOCS_TOKEN"
http_headers = { "X-Team" = "core", Authorization = "Bearer test-val" }
startup_timeout_sec = 20
enabled = true

[mcp_servers.docs.env_http_headers]
"X-Api-Key" = "DOCS_API_KEY"

[agents.reviewer]
description = "Review diffs"
developer_instructions = """
Line one.
Line two with "quotes".
"""

[[history]]
id = 1

[[history]]
id = 2
"#;
        let parsed = parse(doc).unwrap();
        assert_eq!(parsed["model"].as_str(), Some("gpt-5.4"));
        let docs = parsed["mcp_servers"].as_table().unwrap()["docs"].as_table().unwrap();
        assert_eq!(docs["url"].as_str(), Some("https://developers.openai.com/mcp"));
        assert_eq!(docs["startup_timeout_sec"].as_f64(), Some(20.0));
        assert_eq!(docs["enabled"].as_bool(), Some(true));
        assert_eq!(docs["env_http_headers"].as_table().unwrap()["X-Api-Key"].as_str(), Some("DOCS_API_KEY"));
        let reviewer = parsed["agents"].as_table().unwrap()["reviewer"].as_table().unwrap();
        assert_eq!(reviewer["developer_instructions"].as_str(), Some("Line one.\nLine two with \"quotes\".\n"));
        assert_eq!(parsed["history"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn rejects_broken_toml_without_panicking() {
        for bad in [
            "[mcp_servers.broken\ncommand = \"node\"\n",
            "a = \"unterminated\n",
            "a = [1, 2\n",
            "a = { b = 1\n",
            "a = 1\na = 2\n",
            "[x]\na = 1\n[x]\nb = 2\n",
            "key without equals\n",
            "a = 01\n",
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }
}
