//! Text from a console, made safe to show in a terminal.

/// Drop escape sequences whole, then every other control character but the
/// line break and tab that lay out a message, and the characters that hide or
/// reorder text.
pub fn without_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let introducer = match c {
            '\u{1b}' => chars.next(),
            '\u{9b}' => Some('['),
            '\u{9d}' => Some(']'),
            _ => {
                if matches!(c, '\n' | '\t') || !(c.is_control() || is_hidden(c)) {
                    out.push(c);
                }
                continue;
            }
        };
        match introducer {
            // Up to its final byte, or to the end of a line it cannot cross.
            Some('[') => while chars.next_if(|c| matches!(c, ' '..='?')).is_some() {},
            Some(']' | 'P' | 'X' | '^' | '_') => {
                while let Some(c) = chars.next_if(|c| *c != '\n') {
                    if matches!(c, '\u{7}' | '\u{9c}') {
                        break;
                    }
                    if c == '\u{1b}' {
                        chars.next_if_eq(&'\\');
                        break;
                    }
                }
                continue;
            }
            _ => continue,
        }
        chars.next_if(|c| matches!(c, '@'..='~'));
    }
    out
}

/// A finished report, keeping only the colors it was styled with. Any other
/// sequence came with text from a console.
pub fn colors_only(report: &str) -> String {
    let mut out = String::with_capacity(report.len());
    let mut rest = report;
    while let Some((before, color, after)) = split_at_color(rest) {
        out.push_str(&without_escapes(before));
        out.push_str(color);
        rest = after;
    }
    out.push_str(&without_escapes(rest));
    out
}

/// Split at the first `ESC [ digits m`: what is before it, it, and the rest.
fn split_at_color(text: &str) -> Option<(&str, &str, &str)> {
    text.match_indices("\u{1b}[").find_map(|(start, _)| {
        let body = &text[start + 2..];
        let end = body.find(|c: char| !(c.is_ascii_digit() || c == ';'))?;
        body[end..].starts_with('m').then(|| {
            let after = start + 2 + end + 1;
            (&text[..start], &text[start..after], &text[after..])
        })
    })
}

/// `text` on one line, without the characters that can move a cursor,
/// reorder a line, or hide: names come from whoever named the thing.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !is_hidden(*c))
        .collect()
}

/// Characters that take no space or change the order of the ones around them.
fn is_hidden(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

#[cfg(test)]
mod tests {
    use super::colors_only;

    #[test]
    fn a_report_keeps_its_colors_and_nothing_else() {
        assert_eq!(
            colors_only("\u{1b}[31mbad\u{1b}[0m \u{1b}]52;c;aGk=\u{7}name\u{1b}[2J\u{202e}!"),
            "\u{1b}[31mbad\u{1b}[0m name!"
        );
        assert_eq!(colors_only("a\n  b\u{1b}["), "a\n  b");
        assert_eq!(colors_only("x\u{1b}[1;38;5;9mé"), "x\u{1b}[1;38;5;9mé");
    }
}
