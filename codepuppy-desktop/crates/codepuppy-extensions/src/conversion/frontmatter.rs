//! The frontmatter of a Markdown definition: the part of YAML skills and agents are written in, read as
//! the kernel's `parseMarkdown` reads it (`packages/codepuppy-kernel/src/markdown.ts`). Anchors, tags and
//! several documents are not in it: a text with one is not read at all, never in part.

use serde_json::{Map, Number, Value};

/// The fields before the text; none when there is no frontmatter, `None` when it cannot be read.
pub(super) fn frontmatter(content: &str) -> Option<Map<String, Value>> {
    let Some(rest) = content.strip_prefix("---").filter(|rest| !rest.starts_with('-')) else {
        return Some(Map::new());
    };
    let yaml = rest.get(..rest.find("\n---")?)?;
    let lines = yaml.lines().map(|line| {
        let text = line.trim_start_matches(' ');
        Line { indent: line.len() - text.len(), text: text.trim_end().to_owned() }
    });
    let mut reader = Reader { lines: lines.collect(), at: 0 };
    let Some(first) = reader.peek() else { return Some(Map::new()) };
    let fields = reader.map(first)?;
    reader.peek().is_none().then_some(fields)
}

struct Line {
    indent: usize,
    text: String,
}

struct Reader {
    lines: Vec<Line>,
    at: usize,
}

/// What comes before the comment of a line, if it has one.
fn uncommented(text: &str) -> &str {
    text.find(" #").and_then(|at| text.get(..at)).unwrap_or(text).trim_end()
}

/// `key` and what is after its colon.
fn key(text: &str) -> Option<(String, &str)> {
    if text.starts_with(['"', '\'']) {
        let (key, rest) = quoted(text)?;
        let rest = rest.trim_start().strip_prefix(':')?;
        return (rest.is_empty() || rest.starts_with(' ')).then(|| (key, rest.trim_start()));
    }
    let end = match text.find(": ") {
        Some(at) => at,
        None => uncommented(text).strip_suffix(':')?.len(),
    };
    let (key, rest) = (text.get(..end)?, text.get(end + 1..)?);
    let plain = !key.is_empty() && !key.starts_with(['\t', '[', '{', '&', '*', '!', '%', '@', '`', '#', '|', '>']);
    plain.then(|| (key.trim_end().to_owned(), rest.trim_start()))
}

/// The quoted text `text` starts with and what is after it.
fn quoted(text: &str) -> Option<(String, &str)> {
    let mut chars = text.char_indices();
    let (_, quote) = chars.next()?;
    let mut read = String::new();
    while let Some((at, c)) = chars.next() {
        let rest = || text.get(at + c.len_utf8()..);
        match c {
            '\'' if quote == '\'' && rest()?.starts_with('\'') => {
                chars.next();
                read.push('\'');
            }
            c if c == quote => return Some((read, rest()?)),
            '\\' if quote == '"' => {
                let (_, escaped) = chars.next()?;
                read.push(match escaped {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    '0' => '\0',
                    '"' | '\\' | '/' | ' ' => escaped,
                    'x' | 'u' | 'U' => {
                        let digits = match escaped {
                            'x' => 2,
                            'u' => 4,
                            _ => 8,
                        };
                        let digits: String = chars.by_ref().take(digits).map(|(_, digit)| digit).collect();
                        char::from_u32(u32::from_str_radix(&digits, 16).ok()?)?
                    }
                    _ => return None,
                });
            }
            c => read.push(c),
        }
    }
    None
}

/// A text that is not quoted, as what it stands for.
fn plain(text: &str) -> Value {
    match text {
        "" | "~" | "null" | "Null" | "NULL" => return Value::Null,
        "true" | "True" | "TRUE" => return Value::Bool(true),
        "false" | "False" | "FALSE" => return Value::Bool(false),
        _ => {}
    }
    let numeric = text.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.'))
        && text.chars().all(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'));
    let whole = || text.parse::<i64>().ok().map(Number::from);
    let number = numeric.then(|| whole().or_else(|| Number::from_f64(text.parse().ok()?))).flatten();
    number.map_or_else(|| Value::from(text), Value::Number)
}

/// The value in brackets, braces or quotes that `text` starts with, or the plain one up to where the
/// list it is in goes on, and what is after it.
fn flow(text: &str) -> Option<(Value, &str)> {
    let text = text.trim_start();
    let mut rest = match text.chars().next()? {
        '"' | '\'' => return quoted(text).map(|(read, rest)| (Value::from(read), rest)),
        '[' | '{' => text.get(1..)?.trim_start(),
        _ => {
            let (end, _) = text.char_indices().find(|(_, c)| matches!(c, ',' | ']' | '}'))?;
            let read = text.get(..end)?.trim();
            return (!read.is_empty()).then_some((plain(read), text.get(end..)?));
        }
    };
    let (mut list, mut map) = (Vec::new(), Map::new());
    let closes = if text.starts_with('[') { ']' } else { '}' };
    loop {
        if let Some(rest) = rest.strip_prefix(closes) {
            return Some((if closes == ']' { list.into() } else { map.into() }, rest));
        }
        if closes == ']' {
            let (item, after) = flow(rest)?;
            list.push(item);
            rest = after.trim_start();
        } else {
            let at = rest.find(':')?;
            let (key, after) = (rest.get(..at)?.trim(), rest.get(at + 1..)?);
            let key = if key.starts_with(['"', '\'']) { quoted(key)?.0 } else { key.to_owned() };
            let (value, after) = flow(after)?;
            map.insert(key, value);
            rest = after.trim_start();
        }
        rest = match rest.strip_prefix(',') {
            Some(rest) => rest.trim_start(),
            None => rest.starts_with(closes).then_some(rest)?,
        };
    }
}

impl Reader {
    /// How far the next line that says something is indented.
    fn peek(&mut self) -> Option<usize> {
        while self.lines.get(self.at).is_some_and(|line| line.text.is_empty() || line.text.starts_with('#')) {
            self.at += 1;
        }
        self.lines.get(self.at).map(|line| line.indent)
    }

    fn text(&self) -> &str {
        self.lines.get(self.at).map_or("", |line| &line.text)
    }

    fn is_item(&self) -> bool {
        self.text() == "-" || self.text().starts_with("- ")
    }

    fn map(&mut self, indent: usize) -> Option<Map<String, Value>> {
        let mut fields = Map::new();
        while self.peek().is_some_and(|next| next >= indent) {
            if self.lines.get(self.at)?.indent != indent || self.is_item() {
                return None;
            }
            let (key, value) = key(self.text()).map(|(key, value)| (key, value.to_owned()))?;
            self.at += 1;
            let value = self.value(&value, indent)?;
            if fields.insert(key, value).is_some() {
                return None;
            }
        }
        Some(fields)
    }

    fn list(&mut self, indent: usize) -> Option<Value> {
        let mut items = Vec::new();
        while self.peek() == Some(indent) && self.is_item() {
            let line = self.lines.get_mut(self.at)?;
            let item = line.text.get(1..)?.trim_start().to_owned();
            if key(&item).is_some() && !item.starts_with(['"', '\'']) {
                // Its fields go on below its first one.
                line.indent += line.text.len() - item.len();
                line.text = item;
                let below = line.indent;
                items.push(self.map(below)?.into());
            } else {
                self.at += 1;
                items.push(self.value(&item, indent)?);
            }
        }
        Some(items.into())
    }

    /// The value that starts with `text` on the line of its key, which is indented by `indent`.
    fn value(&mut self, text: &str, indent: usize) -> Option<Value> {
        match text.chars().next() {
            None | Some('#') => {
                let Some(below) = self.peek() else { return Some(Value::Null) };
                if self.is_item() && below >= indent {
                    return self.list(below);
                }
                if below <= indent {
                    return Some(Value::Null);
                }
                if key(self.text()).is_some() {
                    return self.map(below).map(Value::from);
                }
                let text = self.text().to_owned();
                self.at += 1;
                self.value(&text, indent)
            }
            Some('|' | '>') => self.block_text(uncommented(text), indent).map(Value::from),
            Some('"' | '\'' | '[' | '{') => {
                // It may go on over the next lines.
                let mut text = text.to_owned();
                loop {
                    if let Some((value, rest)) = flow(&text) {
                        return rest.trim_start().is_empty().then_some(value).or_else(|| {
                            let (value, rest) = flow(&text)?;
                            rest.trim_start().starts_with('#').then_some(value)
                        });
                    }
                    self.peek().filter(|below| *below >= indent)?;
                    text = format!("{text} {}", self.text());
                    self.at += 1;
                }
            }
            Some('&' | '*' | '!' | '%' | '@' | '`') => None,
            Some(_) => {
                // The kernel reads a value with a colon in it word for word when YAML does not take it.
                let is_literal = text.contains(": ") || text.ends_with(':');
                let mut read = if is_literal { text } else { uncommented(text) }.to_owned();
                while self.peek().is_some_and(|below| below > indent) {
                    read = format!("{read} {}", uncommented(self.text()));
                    self.at += 1;
                }
                Some(if is_literal { Value::from(read) } else { plain(&read) })
            }
        }
    }

    /// A text over several lines, as `header` says its line breaks are meant.
    fn block_text(&mut self, header: &str, indent: usize) -> Option<String> {
        let ending = header.get(1..)?;
        if !matches!(ending, "" | "-" | "+") {
            return None;
        }
        let mut own: Option<usize> = None;
        let mut lines: Vec<String> = Vec::new();
        while let Some(line) = self.lines.get(self.at) {
            if line.text.is_empty() {
                lines.push(String::new());
            } else if line.indent > indent && line.indent >= own.unwrap_or(0) {
                let own = *own.get_or_insert(line.indent);
                lines.push(format!("{}{}", " ".repeat(line.indent - own), line.text));
            } else {
                break;
            }
            self.at += 1;
        }
        let after = lines.iter().rev().take_while(|line| line.is_empty()).count();
        lines.truncate(lines.len() - after);
        let mut read = String::new();
        for (at, line) in lines.iter().enumerate() {
            let before = at.checked_sub(1).and_then(|before| lines.get(before));
            let folds = header.starts_with('>') && !line.starts_with(' ');
            match before {
                None => {}
                // A break between two lines of one paragraph is a space, an empty line is a break.
                Some(before) if folds && !before.starts_with(' ') => {
                    if line.is_empty() {
                        read.push('\n');
                    } else if !before.is_empty() {
                        read.push(' ');
                    }
                }
                Some(_) => read.push('\n'),
            }
            read.push_str(line);
        }
        match ending {
            "-" => {}
            _ if lines.is_empty() && ending.is_empty() => {}
            "+" => read.push_str(&"\n".repeat(after + usize::from(!lines.is_empty()))),
            _ => read.push('\n'),
        }
        Some(read)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// `testdata/generate-local-imports.ts` asked the kernel's own reader about each of them.
    #[test]
    fn frontmatter_is_read_as_the_kernel_reads_it_or_not_at_all() {
        let golden: Value = serde_json::from_str(include_str!("../../testdata/local-imports.json")).unwrap();
        for sample in golden["frontmatter"].as_array().unwrap() {
            let text = sample[0].as_str().unwrap();
            assert_eq!(frontmatter(text).map_or(Value::Null, Value::from), sample[1], "{text}");
        }
        for refused in ["---\na: &x b\n---\n", "---\na: *x\n---\n", "---\na: !!str b\n---\n", "---\n\ta: b\n---\n"] {
            assert_eq!(frontmatter(refused), None, "{refused}");
        }
    }
}
