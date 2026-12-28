//! What a sender's text may do. The body may carry the specification's markup
//! subset; everything else in it is shown as the text it is.

/// Longest body kept, in characters. Cut before the markup is read, so that the
/// result is well formed whatever was cut.
pub const BODY_CHARS: usize = 4096;
/// Newlines beyond this many become spaces.
const LINES: usize = 10;
/// Tags nested deeper than this are text.
const DEPTH: usize = 16;

/// A body made safe to show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Body {
    /// Markup for a `GtkLabel`: `b`, `i`, `u` and `a href` only, balanced and
    /// with everything else escaped.
    pub markup: String,
    /// The same without markup.
    pub text: String,
    pub has_links: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tag {
    Bold,
    Italic,
    Underline,
    Link,
}

impl Tag {
    fn name(self) -> &'static str {
        match self {
            Self::Bold => "b",
            Self::Italic => "i",
            Self::Underline => "u",
            Self::Link => "a",
        }
    }
}

#[derive(Debug)]
enum Token {
    Text(String),
    /// The tag, where a link goes (if anywhere allowed), and as written.
    Open(Tag, Option<String>, String),
    Close(Tag, String),
}

/// At most `most` characters of `text`, without control characters other than
/// newlines and tabs.
fn clean(text: &str, most: usize) -> String {
    text.chars()
        .filter(|&c| c == '\n' || c == '\t' || !(c.is_control() || is_noncharacter(c)))
        .take(most)
        .collect()
}

/// Not allowed in XML, which Pango's markup is.
fn is_noncharacter(c: char) -> bool {
    matches!(c, '\u{fffe}' | '\u{ffff}')
}

/// Plain text on one line, for a summary or a name.
pub fn line(text: &str, most: usize) -> String {
    clean(text, most).replace(['\n', '\t', '\u{2028}', '\u{2029}'], " ")
}

fn escape(text: &str, into: &mut String) {
    for c in text.chars() {
        match c {
            '&' => into.push_str("&amp;"),
            '<' => into.push_str("&lt;"),
            '>' => into.push_str("&gt;"),
            '"' => into.push_str("&quot;"),
            '\'' => into.push_str("&apos;"),
            c => into.push(c),
        }
    }
}

/// The character an entity at the start of `text` stands for, and its length.
fn entity(text: &str) -> Option<(char, usize)> {
    // The longest understood, `&#x10FFFF;`, is ten bytes.
    let end = text.bytes().take(12).position(|b| b == b';')?;
    let name = &text[1..end];
    let c = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)
                .filter(|&c| c == '\n' || !(c.is_control() || is_noncharacter(c)))?
        }
    };
    Some((c, end + 1))
}

fn decode(text: &str) -> String {
    let mut decoded = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        decoded.push_str(&rest[..at]);
        rest = &rest[at..];
        let (c, length) = entity(rest).unwrap_or(('&', 1));
        decoded.push(c);
        rest = &rest[length..];
    }
    decoded.push_str(rest);
    decoded
}

/// The quoted value of attribute `name`, if `attributes` is a well-formed list
/// of them.
fn attribute(attributes: &str, name: &str) -> Option<Option<String>> {
    let mut rest = attributes.trim();
    let mut found = None;
    while !rest.is_empty() {
        let (key, after) = rest.split_once('=')?;
        let after = after.trim_start();
        let quote = after.chars().next().filter(|&c| c == '"' || c == '\'')?;
        let (value, after) = after[1..].split_once(quote)?;
        if key.trim().eq_ignore_ascii_case(name) {
            found = Some(decode(value));
        }
        rest = after.trim_start();
    }
    Some(found)
}

/// Links that may be opened.
fn allowed_link(href: &str) -> bool {
    let lower = href.to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
        && !href.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Reads the tag between `<` and `>`, if it is one of the subset.
fn tag(inside: &str) -> Option<Token> {
    let raw = format!("<{inside}>");
    if let Some(name) = inside.strip_prefix('/') {
        let tag = match name.trim_end() {
            "b" => Tag::Bold,
            "i" => Tag::Italic,
            "u" => Tag::Underline,
            "a" => Tag::Link,
            _ => return None,
        };
        return Some(Token::Close(tag, raw));
    }
    let (body, empty) = match inside.strip_suffix('/') {
        Some(body) => (body, true),
        None => (inside, false),
    };
    let (name, attributes) = body
        .split_once(|c: char| c.is_ascii_whitespace())
        .unwrap_or((body, ""));
    match name {
        // Shown by its description; images in the body are not fetched.
        "img" => Some(Token::Text(
            attribute(attributes, "alt")?.unwrap_or_default(),
        )),
        "b" | "i" | "u" if !empty && attributes.trim().is_empty() => {
            let tag = match name {
                "b" => Tag::Bold,
                "i" => Tag::Italic,
                _ => Tag::Underline,
            };
            Some(Token::Open(tag, None, raw))
        }
        "a" if !empty => {
            let href = attribute(attributes, "href")?.filter(|href| allowed_link(href));
            Some(Token::Open(Tag::Link, href, raw))
        }
        _ => None,
    }
}

fn tokens(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        plain.push_str(&decode(&rest[..at]));
        rest = &rest[at..];
        // Up to the next `>`, with no other `<` before it.
        let end = rest[1..].find(['<', '>']).map(|end| end + 1);
        let token = end
            .filter(|&end| rest.as_bytes()[end] == b'>')
            .and_then(|end| Some((tag(&rest[1..end])?, end)));
        match token {
            Some((Token::Text(text), end)) => {
                plain.push_str(&text);
                rest = &rest[end + 1..];
            }
            Some((token, end)) => {
                if !plain.is_empty() {
                    tokens.push(Token::Text(std::mem::take(&mut plain)));
                }
                tokens.push(token);
                rest = &rest[end + 1..];
            }
            None => {
                plain.push('<');
                rest = &rest[1..];
            }
        }
    }
    plain.push_str(&decode(rest));
    if !plain.is_empty() {
        tokens.push(Token::Text(plain));
    }
    tokens
}

/// Makes a body safe.
pub fn body(text: &str) -> Body {
    let tokens = tokens(&clean(text, BODY_CHARS));

    // Which tags have a partner: only those are markup, the rest is text.
    let mut paired = vec![false; tokens.len()];
    let mut open: Vec<(usize, Tag)> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Text(_) => {}
            Token::Open(tag, ..) => {
                let nested_link = *tag == Tag::Link && open.iter().any(|(_, t)| *t == Tag::Link);
                if open.len() < DEPTH && !nested_link {
                    open.push((index, *tag));
                }
            }
            Token::Close(tag, _) => {
                if let Some(at) = open.iter().rposition(|(_, t)| t == tag) {
                    paired[open[at].0] = true;
                    paired[index] = true;
                    // What was opened inside and not closed is text.
                    open.truncate(at);
                }
            }
        }
    }

    let mut result = Body::default();
    let mut lines = 0;
    // Whether each open link has somewhere to go.
    let mut linked = false;
    let mut show = |result: &mut Body, text: &str| {
        let text: String = text
            .chars()
            .map(|c| {
                if !matches!(c, '\n' | '\u{2028}' | '\u{2029}') {
                    return c;
                }
                lines += 1;
                if lines < LINES { '\n' } else { ' ' }
            })
            .collect();
        escape(&text, &mut result.markup);
        result.text.push_str(&text);
    };
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Text(text) => show(&mut result, text),
            Token::Open(_, _, raw) | Token::Close(_, raw) if !paired[index] => {
                show(&mut result, raw);
            }
            Token::Open(Tag::Link, href, _) => {
                linked = href.is_some();
                if let Some(href) = href {
                    result.has_links = true;
                    result.markup.push_str("<a href=\"");
                    escape(href, &mut result.markup);
                    result.markup.push_str("\">");
                }
            }
            Token::Close(Tag::Link, _) => {
                if std::mem::take(&mut linked) {
                    result.markup.push_str("</a>");
                }
            }
            Token::Open(tag, ..) => {
                result.markup.push('<');
                result.markup.push_str(tag.name());
                result.markup.push('>');
            }
            Token::Close(tag, _) => {
                result.markup.push_str("</");
                result.markup.push_str(tag.name());
                result.markup.push('>');
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn markup(text: &str) -> String {
        body(text).markup
    }

    /// Only the four tags, properly nested, and no other `<`, `>` or bare `&`.
    fn well_formed(markup: &str) -> bool {
        let mut open = Vec::new();
        let mut rest = markup;
        while let Some(at) = rest.find(['<', '>', '&']) {
            rest = &rest[at..];
            if rest.starts_with('&') {
                let Some((_, length)) = entity(rest) else {
                    return false;
                };
                rest = &rest[length..];
                continue;
            }
            if rest.starts_with('>') {
                return false;
            }
            let Some(end) = rest.find('>') else {
                return false;
            };
            let inside = &rest[1..end];
            if let Some(name) = inside.strip_prefix('/') {
                if open.pop() != Some(name) {
                    return false;
                }
            } else if let Some(href) = inside.strip_prefix("a href=\"") {
                if !href.ends_with('"') || href[..href.len() - 1].contains(['"', '<']) {
                    return false;
                }
                open.push("a");
            } else if ["b", "i", "u"].contains(&inside) {
                open.push(inside);
            } else {
                return false;
            }
            rest = &rest[end + 1..];
        }
        open.is_empty()
    }

    #[test]
    fn the_subset_is_kept() {
        assert_eq!(
            markup("<b>bold <i>both</i></b> <u>under</u>"),
            "<b>bold <i>both</i></b> <u>under</u>"
        );
        let link = body(r#"see <a href="https://example.org/?a=1&amp;b=2">here</a>"#);
        assert_eq!(
            link.markup,
            r#"see <a href="https://example.org/?a=1&amp;b=2">here</a>"#
        );
        assert_eq!(link.text, "see here");
        assert!(link.has_links);
        assert_eq!(markup(r#"a <img src="/x" alt="cat"/> b"#), "a cat b");
    }

    #[test]
    fn anything_else_is_text() {
        assert_eq!(
            markup("<script>alert(1)</script>"),
            "&lt;script&gt;alert(1)&lt;/script&gt;"
        );
        assert_eq!(
            markup(r#"<span size="999999">x</span>"#),
            "&lt;span size=&quot;999999&quot;&gt;x&lt;/span&gt;"
        );
        assert_eq!(markup("a < b > c & d"), "a &lt; b &gt; c &amp; d");
        assert_eq!(markup("<b>never closed"), "&lt;b&gt;never closed");
        assert_eq!(markup("closed </i>"), "closed &lt;/i&gt;");
        assert_eq!(markup("<b><i>x</b></i>"), "<b>&lt;i&gt;x</b>&lt;/i&gt;");
        assert_eq!(markup("<b x=1>y</b>"), "&lt;b x=1&gt;y&lt;/b&gt;");
        assert_eq!(markup("<<b>x</b>"), "&lt;<b>x</b>");
        assert_eq!(markup("x <"), "x &lt;");
        assert_eq!(markup("&nbsp; &amp; &#65; &#x41;"), "&amp;nbsp; &amp; A A");
        assert_eq!(markup("a\u{1}b&#1;c\u{ffff}"), "ab&amp;#1;c");
    }

    #[test]
    fn links_go_only_where_they_may() {
        for href in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https://a b",
            "x",
        ] {
            let shown = body(&format!(r#"<a href="{href}">here</a>"#));
            assert_eq!((shown.markup.as_str(), shown.has_links), ("here", false));
        }
        let quoted = markup(r#"<a href='https://x/"><b>'>y</a>"#);
        assert!(well_formed(&quoted), "{quoted}");
        // A link in a link.
        let nested = markup(r#"<a href="https://a"><a href="https://b">c</a></a>"#);
        assert!(well_formed(&nested), "{nested}");
        assert_eq!(nested.matches("<a ").count(), 1);
    }

    #[test]
    fn length_lines_and_depth_are_bounded() {
        let long = body(&"é".repeat(100_000));
        assert_eq!(long.text.chars().count(), BODY_CHARS);
        let tall = body(&"x\n".repeat(1000));
        assert_eq!(tall.text.matches('\n').count(), LINES - 1);
        let deep = format!("{}x{}", "<b>".repeat(100), "</b>".repeat(100));
        let shown = markup(&deep);
        assert!(well_formed(&shown));
        assert_eq!(shown.matches("<b>").count(), DEPTH);
        assert_eq!(line("a\nb\u{7}c", 3), "a b");
    }

    #[test]
    fn whatever_is_sent_comes_out_well_formed() {
        let pieces = [
            "<",
            ">",
            "/",
            "b",
            "a",
            "i",
            " ",
            "href=",
            "\"",
            "'",
            "&",
            ";",
            "amp",
            "#",
            "<b>",
            "</b>",
            "<a href=\"https://x\">",
            "</a>",
            "<img alt=\"<\"/>",
            "é",
            "\n",
            "=",
        ];
        // A small generator, so that a failure can be repeated.
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        for _ in 0..5000 {
            let mut text = String::new();
            for _ in 0..24 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                text.push_str(pieces[(seed % pieces.len() as u64) as usize]);
            }
            let shown = markup(&text);
            assert!(well_formed(&shown), "{text:?} became {shown:?}");
        }
    }
}
