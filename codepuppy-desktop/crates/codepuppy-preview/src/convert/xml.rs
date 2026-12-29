//! The elements and text of an XML document, one after another.
//!
//! It checks no schema and expands no entity but the five of XML itself and character references, so
//! a document cannot make it read anything else or grow. It ends where the document stops making
//! sense, which is where a part that was cut ends.

pub(crate) enum Event<'a> {
    Open(Tag<'a>),
    /// The local name of the element that ends; one without content ends right after it opened.
    Close(&'a str),
    Text(String),
}

/// An opening tag.
#[derive(Clone, Copy)]
pub(crate) struct Tag<'a> {
    /// The name without its namespace prefix.
    pub(crate) name: &'a str,
    attributes: &'a str,
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

impl<'a> Tag<'a> {
    /// Every attribute as it is written: its name, prefix included, and its raw value.
    pub(crate) fn attributes(self) -> impl Iterator<Item = (&'a str, &'a str)> {
        let mut rest = self.attributes;
        std::iter::from_fn(move || {
            let (name, after) = rest.split_once('=')?;
            let after = after.trim_start();
            let quote = after.chars().next().filter(|quote| matches!(quote, '"' | '\''))?;
            let (value, after) = after.get(1..)?.split_once(quote)?;
            rest = after;
            Some((name.trim(), value))
        })
    }

    /// The attribute `name`, which has no prefix.
    pub(crate) fn plain(self, name: &str) -> Option<String> {
        self.attributes().find(|(known, _)| *known == name).map(|(_, value)| unescaped(value))
    }

    /// The attribute `name` in some namespace, such as `r:id` next to an `id` of its own.
    pub(crate) fn prefixed(self, name: &str) -> Option<String> {
        let in_namespace = |known: &str| known.contains(':') && local(known) == name;
        self.attributes().find(|(known, _)| in_namespace(known)).map(|(_, value)| unescaped(value))
    }
}

fn unescaped(raw: &str) -> String {
    let mut text = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((before, after)) = rest.split_once('&') {
        text.push_str(before);
        let meant = after.split_once(';').and_then(|(name, after)| {
            let code = |digits: &str, radix| u32::from_str_radix(digits, radix).ok().and_then(char::from_u32);
            let meant = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => match name.strip_prefix('#')? {
                    hex if hex.starts_with(['x', 'X']) => code(hex.get(1..)?, 16)?,
                    digits => code(digits, 10)?,
                },
            };
            Some((meant, after))
        });
        // An `&` that starts no reference stands for itself.
        let (meant, after) = meant.unwrap_or(('&', after));
        text.push(meant);
        rest = after;
    }
    text.push_str(rest);
    text
}

pub(crate) struct Xml<'a> {
    rest: &'a str,
    /// The end of an element that had no content.
    closing: Option<&'a str>,
}

impl<'a> Xml<'a> {
    pub(crate) fn new(document: &'a str) -> Self {
        Self { rest: document, closing: None }
    }

    /// What comes behind the last event.
    pub(crate) fn rest(&self) -> &'a str {
        self.rest
    }

    /// Passes over the rest of the element `name` that just opened.
    pub(crate) fn pass(&mut self, name: &str) {
        let mut open = 1;
        while open > 0 {
            match self.next() {
                Some(Event::Open(tag)) if tag.name == name => open += 1,
                Some(Event::Close(closed)) if closed == name => open -= 1,
                Some(_) => {}
                None => return,
            }
        }
    }
}

impl<'a> Iterator for Xml<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        if let Some(name) = self.closing.take() {
            return Some(Event::Close(name));
        }
        loop {
            let markup = self.rest.find('<').unwrap_or(self.rest.len());
            if markup > 0 {
                let (text, rest) = self.rest.split_at(markup);
                self.rest = rest;
                return Some(Event::Text(unescaped(text)));
            }
            let markup = self.rest.strip_prefix('<')?;
            if let Some(comment) = markup.strip_prefix("!--") {
                self.rest = comment.split_once("-->")?.1;
            } else if let Some(data) = markup.strip_prefix("![CDATA[") {
                let (text, rest) = data.split_once("]]>")?;
                self.rest = rest;
                return Some(Event::Text(text.to_owned()));
            } else if let Some(instruction) = markup.strip_prefix('?') {
                self.rest = instruction.split_once("?>")?.1;
            } else if markup.starts_with('!') {
                // A document type. What it declares is not used, so an entity of its own stays as written.
                let (declared, rest) = markup.split_once('>')?;
                let own = markup.split_once('[').filter(|(before, _)| before.len() < declared.len());
                self.rest = match own {
                    Some((_, declarations)) => declarations.split_once(']')?.1.split_once('>')?.1,
                    None => rest,
                };
            } else {
                // A `>` may stand in an attribute's value.
                let mut quote = None;
                let end = markup.find(|letter| match quote {
                    Some(open) => {
                        if letter == open {
                            quote = None;
                        }
                        false
                    }
                    None => {
                        quote = Some(letter).filter(|letter| matches!(letter, '"' | '\''));
                        letter == '>'
                    }
                })?;
                let (tag, rest) = (markup.get(..end)?, markup.get(end + 1..)?);
                self.rest = rest;
                if let Some(name) = tag.strip_prefix('/') {
                    return Some(Event::Close(local(name.trim())));
                }
                let (tag, empty) = tag.strip_suffix('/').map_or((tag, false), |tag| (tag, true));
                let (name, attributes) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
                let name = local(name);
                self.closing = empty.then_some(name);
                return Some(Event::Open(Tag { name, attributes }));
            }
        }
    }
}
