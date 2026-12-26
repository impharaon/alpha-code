//! What a shell command says, as far as this process has to know it before anything runs outside the fence. It is no
//! shell: it tells the single commands of a text apart, and reads the words that mean what they say. What it does not
//! follow stays in the fence.

use std::str::Chars;

/// A word as it is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Word<'a> {
    /// Where it begins, in bytes.
    pub start: usize,
    pub raw: &'a str,
}

/// One command: a program and its arguments, with what is written in front of it, and without what it redirects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Single<'a> {
    pub words: Vec<Word<'a>>,
    /// The shells of their own it is in, `( … )`, from the outer one to the inner one.
    pub shells: Vec<usize>,
}

/// The commands of `text` that run once, in their order. Those of a loop, a branch, a function or a substitution are
/// none of them. `None` when `text` leaves something open.
pub(super) fn singles(text: &str) -> Option<Vec<Single<'_>>> {
    let mut reader = Reader { text, ..Reader::default() };
    reader.read()?;
    Some(reader.found)
}

/// What `raw` means when the shell passes it on as it is, without an expansion (`staticWord`).
pub(super) fn static_word(raw: &str) -> Option<String> {
    word_of(raw, None)
}

/// The same where the shell puts `home`, the home of the user, for `~` and `$HOME`.
pub(super) fn word_at_home(raw: &str, home: &str) -> Option<String> {
    // It does for `~` at the beginning of a word, and of what a variable is given.
    let given = super::installs::assigned_name(raw).map_or(0, |name| name.len() + 1);
    let (name, value) = raw.split_at(given);
    match value.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with('/')) {
        Some(rest) => Some(format!("{name}{home}{}", word_of(rest, Some(home))?)),
        None => word_of(raw, Some(home)),
    }
}

/// What follows a `$` and the name of the home of the user after it.
fn after_home(rest: &str) -> Option<Chars<'_>> {
    let is_part = |next: char| next.is_ascii_alphanumeric() || next == '_';
    let plain = || rest.strip_prefix("HOME").filter(|after| !after.starts_with(is_part));
    rest.strip_prefix("{HOME}").or_else(plain).map(str::chars)
}

fn word_of(raw: &str, home: Option<&str>) -> Option<String> {
    let mut value = String::with_capacity(raw.len());
    let mut rest = raw.chars();
    while let Some(next) = rest.next() {
        match next {
            '\'' => {
                let (quoted, after) = rest.as_str().split_once('\'')?;
                value.push_str(quoted);
                rest = after.chars();
            }
            '"' => loop {
                match rest.next()? {
                    '"' => break,
                    '$' => {
                        value.push_str(home?);
                        rest = after_home(rest.as_str())?;
                    }
                    '`' => return None,
                    '\\' => match rest.next()? {
                        '\n' => return None,
                        escaped @ ('$' | '`' | '"' | '\\') => value.push(escaped),
                        other => value.extend(['\\', other]),
                    },
                    other => value.push(other),
                }
            },
            '\\' => value.push(rest.next().filter(|escaped| *escaped != '\n')?),
            '$' => {
                value.push_str(home?);
                rest = after_home(rest.as_str())?;
            }
            _ if next.is_ascii_alphanumeric() || "_@%+=:,./-".contains(next) => value.push(next),
            _ => return None,
        }
    }
    Some(value)
}

/// How deep one expansion may lie in another.
const DEEPEST: usize = 32;
const REDIRECTIONS: [&str; 10] = ["<<<", "<<-", "<<", "<&", "<>", "<", ">>", ">&", ">|", ">"];

#[derive(Default)]
struct Reader<'a> {
    text: &'a str,
    at: usize,
    depth: usize,
    /// The words of the command that is read.
    words: Vec<Word<'a>>,
    /// What ends the texts that begin with the next line, and whether tabs may stand before it.
    texts: Vec<(String, bool)>,
    shells: Vec<usize>,
    /// For each `{` whether it holds a function.
    groups: Vec<bool>,
    /// The next `{` does.
    defines: bool,
    /// How many loops and branches are open.
    open: usize,
    found: Vec<Single<'a>>,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        self.text.get(self.at..).unwrap_or_default()
    }

    fn next(&self) -> Option<char> {
        self.rest().chars().next()
    }

    /// Passes over one character.
    fn skip(&mut self) -> Option<()> {
        self.at += self.next()?.len_utf8();
        Some(())
    }

    fn read(&mut self) -> Option<()> {
        while let Some(next) = self.next() {
            let rest = self.rest();
            match next {
                ' ' | '\t' => self.skip()?,
                '\\' if rest.starts_with("\\\n") => self.at += 2,
                '#' => self.at += rest.find('\n').unwrap_or(rest.len()),
                '\n' => {
                    self.end();
                    self.skip()?;
                    self.pass_texts();
                }
                '(' => {
                    // `name ()` says what `name` does.
                    self.defines = self.words.len() == 1 && rest[1..].trim_start_matches([' ', '\t']).starts_with(')');
                    if self.defines {
                        self.words.clear();
                    }
                    self.end();
                    self.shells.push(self.at);
                    self.skip()?;
                }
                ')' => {
                    self.end();
                    self.shells.pop();
                    self.skip()?;
                }
                '&' if rest.starts_with("&>") => {
                    self.skip()?;
                    self.redirect()?;
                }
                ';' | '|' | '&' => {
                    self.end();
                    self.skip()?;
                }
                '<' | '>' if !rest[1..].starts_with('(') => self.redirect()?,
                _ => {
                    let start = self.at;
                    let raw = self.word()?;
                    self.words.push(Word { start, raw });
                }
            }
        }
        self.end();
        Some(())
    }

    /// The command that was read is whole.
    fn end(&mut self) {
        let mut words = std::mem::take(&mut self.words);
        while let Some(first) = words.first() {
            match first.raw {
                "{" => self.groups.push(std::mem::take(&mut self.defines)),
                "}" => {
                    self.groups.pop();
                }
                "if" | "for" | "while" | "until" | "case" | "select" => self.open += 1,
                "fi" | "done" | "esac" => self.open = self.open.saturating_sub(1),
                "then" | "do" | "else" | "elif" | "!" => {}
                "function" => {
                    self.defines = true;
                    let body = words.iter().position(|word| word.raw == "{").unwrap_or(words.len());
                    words.drain(..body);
                    continue;
                }
                _ => break,
            }
            words.remove(0);
        }
        if !words.is_empty() && self.open == 0 && !self.groups.contains(&true) {
            self.found.push(Single { words, shells: self.shells.clone() });
        }
    }

    /// Passes over the texts the last line announced.
    fn pass_texts(&mut self) {
        for (end, may_be_indented) in std::mem::take(&mut self.texts) {
            loop {
                let rest = self.rest();
                let line = rest.split('\n').next().unwrap_or_default();
                self.at = (self.at + line.len() + 1).min(self.text.len());
                let line = if may_be_indented { line.trim_start_matches('\t') } else { line };
                if line == end || self.at == self.text.len() {
                    break;
                }
            }
        }
    }

    /// Passes over a redirection, with the number in front of it and what it leads to.
    fn redirect(&mut self) -> Option<()> {
        let is_its_number = |word: &Word<'_>| {
            word.start + word.raw.len() == self.at && word.raw.bytes().all(|byte| byte.is_ascii_digit())
        };
        if self.words.last().is_some_and(is_its_number) {
            self.words.pop();
        }
        let operator = REDIRECTIONS.into_iter().find(|operator| self.rest().starts_with(operator))?;
        self.at += operator.len();
        while let Some(blank) = [" ", "\t", "\\\n"].into_iter().find(|blank| self.rest().starts_with(blank)) {
            self.at += blank.len();
        }
        let target = self.word()?;
        if operator == "<<" || operator == "<<-" {
            let plain = |word: &str| word.replace(['\'', '"', '\\'], "");
            self.texts.push((plain(target), operator == "<<-"));
        }
        Some(())
    }

    /// The word that begins here, as it is written. `None` when none does.
    fn word(&mut self) -> Option<&'a str> {
        let start = self.at;
        while let Some(next) = self.next() {
            match next {
                ' ' | '\t' | '\n' | ';' | '|' | '&' | '(' | ')' => break,
                '<' | '>' if !self.rest()[1..].starts_with('(') => break,
                '<' | '>' => {
                    self.at += 2;
                    self.until(')')?;
                }
                _ => self.piece()?,
            }
        }
        self.text.get(start..self.at).filter(|raw| !raw.is_empty())
    }

    /// Passes over one character, or over all of a quotation or an expansion.
    fn piece(&mut self) -> Option<()> {
        let rest = self.rest();
        match self.next()? {
            '\\' => {
                self.skip()?;
                self.skip()
            }
            '\'' => {
                self.at += rest[1..].find('\'')? + 2;
                Some(())
            }
            '"' => {
                self.skip()?;
                while self.next()? != '"' {
                    match self.next()? {
                        '\\' => {
                            self.skip()?;
                            self.skip()?;
                        }
                        '$' | '`' => self.expansion()?,
                        _ => self.skip()?,
                    }
                }
                self.skip()
            }
            '$' if rest.starts_with("$'") => {
                self.at += 2;
                while self.next()? != '\'' {
                    if self.next()? == '\\' {
                        self.skip()?;
                    }
                    self.skip()?;
                }
                self.skip()
            }
            '$' | '`' => self.expansion(),
            _ => self.skip(),
        }
    }

    fn expansion(&mut self) -> Option<()> {
        let rest = self.rest();
        if rest.starts_with("$(") {
            self.at += 2;
            self.until(')')
        } else if rest.starts_with("${") {
            self.at += 2;
            self.until('}')
        } else if rest.starts_with('$') {
            self.skip()
        } else {
            self.skip()?;
            while self.next()? != '`' {
                if self.next()? == '\\' {
                    self.skip()?;
                }
                self.skip()?;
            }
            self.skip()
        }
    }

    /// Passes over everything up to the `close` that belongs to what was opened.
    fn until(&mut self, close: char) -> Option<()> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return None;
        }
        loop {
            match self.next()? {
                next if next == close => break,
                '(' if close == ')' => {
                    self.skip()?;
                    self.until(close)?;
                }
                _ => self.piece()?,
            }
        }
        self.depth -= 1;
        self.skip()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn read(text: &str) -> Vec<Vec<&str>> {
        let singles = singles(text).unwrap();
        singles.into_iter().map(|single| single.words.into_iter().map(|word| word.raw).collect()).collect()
    }

    #[test]
    fn the_commands_of_a_text_are_told_apart_without_what_they_redirect() {
        let cases: [(&str, &[&[&str]]); 12] = [
            ("a 'b;c' \"d|$(e; f)\" && g\\ h & i", &[&["a", "'b;c'", "\"d|$(e; f)\""], &["g\\ h"], &["i"]]),
            ("a 2>&1 >out b | c &>all <in", &[&["a", "b"], &["c"]]),
            ("a 2 >out 3<&- b2>x", &[&["a", "2", "b2"]]),
            ("a <<'E;' b\nbrew list\nE;\nc", &[&["a", "b"], &["c"]]),
            ("a <<-E\n\tbrew list\n\tE\nc", &[&["a"], &["c"]]),
            ("a # brew list\nb#c", &[&["a"], &["b#c"]]),
            ("a \\\n b", &[&["a", "b"]]),
            ("{ a; } && (b; c)", &[&["a"], &["b"], &["c"]]),
            ("if a; then b; else c; fi; d", &[&["d"]]),
            ("for x in a b; do while c; do d; done; e; done; f", &[&["f"]]),
            ("f() { a; }; function g { b; }; c", &[&["c"]]),
            ("diff <(a; b) `c; d` $'e\\'; f'", &[&["diff", "<(a; b)", "`c; d`", "$'e\\'; f'"]]),
        ];
        for (text, expected) in cases {
            assert_eq!(read(text), expected, "{text}");
        }
        let deep = format!("{}a{}", "$(".repeat(100_000), ")".repeat(100_000));
        for open in ["a 'b", "a \"b", "a $(b", "a `b", "a >", "a ${b", "a \\", &deep] {
            assert_eq!(singles(open), None, "{}", &open[..open.len().min(20)]);
        }
    }
}
