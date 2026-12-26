//! Which words of a piece of code have a colour: comments, strings, numbers, keywords and the names of
//! functions, line by line and by the same few rules for every language (`design-system/rich/code-tokens.ts`).

use std::ops::Range;

/// What a coloured word is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Token {
    Keyword,
    Text,
    Function,
    Comment,
    Number,
}

/// The words with a colour in order, and where they are.
pub(crate) type Tokens = Vec<(Range<usize>, Token)>;

/// What goes on over the end of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Open {
    Comment,
    Backtick,
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "const"
            | "let"
            | "var"
            | "function"
            | "return"
            | "if"
            | "else"
            | "for"
            | "while"
            | "do"
            | "switch"
            | "case"
            | "break"
            | "continue"
            | "new"
            | "class"
            | "extends"
            | "import"
            | "from"
            | "export"
            | "default"
            | "async"
            | "await"
            | "try"
            | "catch"
            | "finally"
            | "throw"
            | "typeof"
            | "instanceof"
            | "in"
            | "of"
            | "interface"
            | "type"
            | "enum"
            | "public"
            | "private"
            | "protected"
            | "static"
            | "readonly"
            | "def"
            | "lambda"
            | "elif"
            | "pass"
            | "raise"
            | "with"
            | "as"
            | "yield"
            | "None"
            | "True"
            | "False"
            | "and"
            | "or"
            | "not"
            | "is"
            | "fn"
            | "pub"
            | "mut"
            | "impl"
            | "struct"
            | "trait"
            | "use"
            | "mod"
            | "match"
            | "loop"
            | "package"
            | "func"
            | "go"
            | "defer"
            | "select"
            | "chan"
            | "map"
            | "range"
            | "nil"
            | "true"
            | "false"
            | "null"
            | "undefined"
            | "this"
            | "self"
            | "echo"
            | "then"
            | "fi"
            | "done"
            | "esac"
            | "local"
    )
}

/// Whether `#` starts a comment in `language`.
fn has_hash_comments(language: &str) -> bool {
    matches!(language, "python" | "py" | "bash" | "sh" | "shell" | "zsh" | "yaml" | "yml" | "toml" | "ruby" | "rb")
}

/// The words of `code` that have a colour. `language` is the word after a fence; lines end in `\n`.
pub(crate) fn tokens(code: &str, language: &str) -> Tokens {
    let language = language.to_ascii_lowercase();
    if matches!(&*language, "md" | "markdown" | "mdx") {
        return markdown_tokens(code);
    }
    let has_hash = has_hash_comments(&language);
    let mut tokens = Tokens::new();
    let mut open = None;
    let mut start = 0;
    for line in code.split('\n') {
        let mut at = 0;
        while at < line.len() {
            let (length, token) = piece(line, at, has_hash, &mut open);
            if let Some(token) = token {
                put(&mut tokens, start + at..start + at + length, token);
            }
            at += length;
        }
        start += line.len() + 1;
    }
    tokens
}

/// One more word, or more of the last one.
fn put(tokens: &mut Tokens, place: Range<usize>, token: Token) {
    match tokens.last_mut() {
        Some((last, same)) if *same == token && last.end == place.start => last.end = place.end,
        _ => tokens.push((place, token)),
    }
}

/// The piece of `line` that begins at `at`: how long it is, and what.
fn piece(line: &str, at: usize, has_hash: bool, open: &mut Option<Open>) -> (usize, Option<Token>) {
    let rest = &line[at..];
    match open.take() {
        Some(Open::Comment) => {
            return until(rest, rest.find("*/").map(|end| end + 2), Token::Comment, open, Open::Comment);
        }
        Some(Open::Backtick) => return until(rest, close(rest, '`'), Token::Text, open, Open::Backtick),
        None => {}
    }
    if rest.starts_with("//") || (has_hash && rest.starts_with('#')) {
        return (rest.len(), Some(Token::Comment));
    }
    if let Some(comment) = rest.strip_prefix("/*") {
        return until(rest, comment.find("*/").map(|end| end + 4), Token::Comment, open, Open::Comment);
    }
    let first = rest.chars().next().unwrap_or_default();
    if matches!(first, '"' | '\'' | '`') {
        let end = close(&rest[1..], first).map(|end| end + 1);
        // Only a text in backticks goes on in the next line.
        return match first {
            '`' => until(rest, end, Token::Text, open, Open::Backtick),
            _ => (end.unwrap_or(rest.len()), Some(Token::Text)),
        };
    }
    let is_inside_word = line[..at].chars().next_back().is_some_and(is_of_word);
    if let Some(length) = number(rest).filter(|_| !is_inside_word) {
        return (length, Some(Token::Number));
    }
    let length = rest.find(|letter| !is_of_word(letter)).unwrap_or(rest.len());
    if length == 0 || first.is_ascii_digit() {
        return (first.len_utf8(), None);
    }
    let (word, after) = rest.split_at(length);
    let is_called = after.trim_start().starts_with('(');
    (length, if is_keyword(word) { Some(Token::Keyword) } else { is_called.then_some(Token::Function) })
}

/// A piece up to `end`, or the whole rest of the line and on.
fn until(
    rest: &str,
    end: Option<usize>,
    token: Token,
    open: &mut Option<Open>,
    goes_on: Open,
) -> (usize, Option<Token>) {
    *open = end.is_none().then_some(goes_on);
    (end.unwrap_or(rest.len()), Some(token))
}

/// Where the text in `quote`s ends that `rest` goes on with. A backslash takes the next letter with it.
fn close(rest: &str, quote: char) -> Option<usize> {
    let mut letters = rest.char_indices();
    while let Some((at, letter)) = letters.next() {
        if letter == '\\' {
            letters.next();
        } else if letter == quote {
            return Some(at + 1);
        }
    }
    None
}

fn is_of_word(letter: char) -> bool {
    letter.is_ascii_alphanumeric() || matches!(letter, '_' | '$')
}

/// How long the number is that `rest` begins with: `0x1F`, `1_000`, `1.5`, `2e-3`. It ends where a word does.
fn number(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let run = |from: usize, is_part: fn(&u8) -> bool| {
        bytes.get(from..).map_or(0, |bytes| bytes.iter().take_while(|byte| is_part(byte)).count())
    };
    let digits =
        |from: usize| Some(run(from, u8::is_ascii_digit)).filter(|digits| *digits > 0).map(|digits| from + digits);
    let ends_word = |end: &usize| !bytes.get(*end).is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_');

    digits(0)?;
    let hex = rest.get(..2).filter(|start| start.eq_ignore_ascii_case("0x")).map(|_| 2 + run(2, u8::is_ascii_hexdigit));
    let whole = run(0, |byte| byte.is_ascii_digit() || *byte == b'_');
    let part = rest[whole..].starts_with('.').then(|| digits(whole + 1)).flatten();
    let power = |from: usize| {
        let sign = usize::from(matches!(bytes.get(from + 1), Some(b'+' | b'-')));
        matches!(bytes.get(from), Some(b'e' | b'E')).then(|| digits(from + 1 + sign)).flatten()
    };
    let ends = [hex.filter(|end| *end > 2), part.and_then(power), part, power(whole), Some(whole)];
    ends.into_iter().flatten().find(ends_word)
}

/// Markdown as it was written: headings, fences and code have a colour, for the words are words.
fn markdown_tokens(code: &str) -> Tokens {
    let mut tokens = Tokens::new();
    let mut is_fenced = false;
    let mut start = 0;
    for line in code.split('\n') {
        let words = line.trim_start_matches([' ', '\t']);
        let begins = |mark: &str| line.len() - words.len() <= 3 && words.starts_with(mark);
        let marks = words.len() - words.trim_start_matches('#').len();
        let is_heading = begins("#") && marks <= 6 && words[marks..].chars().next().is_none_or(char::is_whitespace);
        let whole = start..start + line.len();
        if begins("```") || begins("~~~") {
            is_fenced = !is_fenced;
            tokens.push((whole, Token::Comment));
        } else if is_fenced || is_heading {
            tokens.push((whole, if is_fenced { Token::Text } else { Token::Keyword }));
        } else {
            let mut at = 0;
            while let Some(begin) = line[at..].find('`').map(|begin| at + begin) {
                match line[begin + 1..].find('`') {
                    Some(0) => at = begin + 1,
                    Some(length) => {
                        at = begin + length + 2;
                        put(&mut tokens, start + begin..start + at, Token::Text);
                    }
                    None => break,
                }
            }
        }
        start += line.len() + 1;
    }
    tokens.retain(|(place, _)| !place.is_empty());
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words of `code` with a colour, each after the letter the released client marks them with.
    fn marked(code: &str, language: &str) -> Vec<String> {
        let letter = |token| match token {
            Token::Keyword => 'k',
            Token::Text => 's',
            Token::Function => 'f',
            Token::Comment => 'c',
            Token::Number => 'n',
        };
        tokens(code, language).into_iter().map(|(place, token)| format!("{} {}", letter(token), &code[place])).collect()
    }

    #[test]
    fn a_line_of_code_has_its_words_in_colours() {
        let line = "export function total(items) { return `¥${items}` + 'a\\'b' // 合计";
        let words = ["k export", "k function", "f total", "k return", "s `¥${items}`", "s 'a\\'b'", "c // 合计"];
        assert_eq!(marked(line, "ts"), words);
        // A name is one of a function only before its bracket, and a keyword is a keyword before one too.
        assert_eq!(marked("total + total (1) if(x)", ""), ["f total", "n 1", "k if"]);
        // A quote that is not closed ends with the line.
        assert_eq!(marked("say \"it\nthen", ""), ["s \"it", "k then"]);
    }

    #[test]
    fn a_comment_and_a_text_in_backticks_go_on_over_lines() {
        assert_eq!(marked("a /* one\ntwo */ let", "js"), ["c /* one", "c two */", "k let"]);
        assert_eq!(marked("`one\ntwo` let", "js"), ["s `one", "s two`", "k let"]);
        assert_eq!(marked("/* a */ /* b", "js"), ["c /* a */", "c /* b"]);
    }

    #[test]
    fn a_hash_starts_a_comment_in_the_languages_that_have_it() {
        assert_eq!(marked("ls # all", "sh"), ["c # all"]);
        assert_eq!(marked("ls # all", "Python"), ["c # all"]);
        assert_eq!(marked("#[test]\nfn", "rust"), ["k fn"]);
    }

    #[test]
    fn a_number_ends_where_a_word_does() {
        assert_eq!(marked("0x1F 1_000 1.5 2e-3 7", ""), ["n 0x1F", "n 1_000", "n 1.5", "n 2e-3", "n 7"]);
        // One in a word is none, and of `1.5px` the 5 belongs to a word.
        assert_eq!(marked("v2 utf8 100px 1.5px 0xZZ", ""), ["n 1"]);
        assert_eq!(marked("1.5.3 3.14e", ""), ["n 1.5", "n 3", "n 3"]);
    }

    #[test]
    fn markdown_as_it_was_written_has_only_its_marks_in_colours() {
        let text = "## if 1\nan `if` and ``\n```sh\nls 1\n```\n    # no\n####### no";
        assert_eq!(marked(text, "md"), ["k ## if 1", "s `if`", "c ```sh", "s ls 1", "c ```"]);
    }
}
