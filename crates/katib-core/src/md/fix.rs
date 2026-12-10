//! Rewrites of what q2 reads otherwise than CommonMark into the form q2 reads as
//! meant: `#` headings, inline links, fenced code with attributes, and lists.

use std::ops::Range;

use super::{Fix, Kind, LinkDefinition, Node};

/// A link label as labels match: lower case, white space runs as one space.
pub(super) fn label(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// An underlined (setext) heading at `range` as a `#` heading. Only at the start of a
/// line: in a quote or list item, the lines carry markers this would drop.
pub(super) fn setext(source: &str, range: Range<usize>) -> Option<Fix> {
    if range.start > 0 && source.as_bytes()[range.start - 1] != b'\n' {
        return None;
    }
    let text = source[range.clone()].trim_end();
    let (body, underline) = text.rsplit_once('\n')?;
    let level = if underline.trim_start().starts_with('=') {
        "#"
    } else {
        "##"
    };
    let title: Vec<_> = body.lines().map(str::trim).collect();
    Some(Fix {
        label: "Write as a # heading".into(),
        range: range.start..range.start + text.len(),
        text: format!("{level} {}", title.join(" ")),
    })
}

/// A reference link's (or image's) source split: whether it is an image, its text,
/// and its label. `s` is `[a][b]`, `[a]` (collapsed `[a][]` without its `[]`) or `![..]..`.
pub(super) fn reference_parts(s: &str) -> Option<(bool, &str, &str)> {
    let image = s.starts_with('!');
    let inner = s.strip_prefix('!').unwrap_or(s);
    let inner = inner.strip_prefix('[')?.strip_suffix(']')?;
    Some(match inner.rfind("][") {
        Some(i) => (image, &inner[..i], &inner[i + 2..]),
        None => (image, inner, inner),
    })
}

/// The reference link at `range` as an inline link, from its definition in `defs`.
pub(super) fn reference_link(
    source: &str,
    range: Range<usize>,
    defs: &[LinkDefinition],
) -> Option<Fix> {
    let (image, text, name) = reference_parts(&source[range.clone()])?;
    let name = label(name);
    let def = defs.iter().find(|d| d.label == name)?;
    let dest = if def.dest.is_empty()
        || def
            .dest
            .contains(|c: char| c.is_whitespace() || "()<>".contains(c))
    {
        format!("<{}>", def.dest)
    } else {
        def.dest.clone()
    };
    let title = def
        .title
        .as_ref()
        .map(|t| format!(" \"{}\"", t.replace('"', "\\\"")))
        .unwrap_or_default();
    let bang = if image { "!" } else { "" };
    Some(Fix {
        label: "Write as an inline link".into(),
        range,
        text: format!("{bang}[{text}]({dest}{title})"),
    })
}

/// Delete the link definition at `range`: its whole line when it has one to itself, and
/// a blank line after it when one is before it too.
pub(super) fn delete_definition(source: &str, range: Range<usize>) -> Fix {
    let start = source[..range.start].rfind('\n').map_or(0, |i| i + 1);
    let end = source[range.end..]
        .find('\n')
        .map_or(source.len(), |i| range.end + i + 1);
    let alone = source[start..range.start]
        .chars()
        .all(|c| c == '>' || c.is_whitespace())
        && source[range.end..end].trim().is_empty();
    let range = if alone {
        let blank_before = start == 0 || source[..start - 1].ends_with('\n');
        let next_end = source[end..].find('\n').map(|i| end + i + 1);
        match next_end {
            Some(e) if blank_before && source[end..e].trim().is_empty() => start..e,
            _ => start..end,
        }
    } else {
        range
    };
    Fix {
        label: "Delete this definition, which no link uses".into(),
        range,
        text: String::new(),
    }
}

/// The definition list group in block `text` holding the definition at `at`, as a
/// list: `- **term**: definition`, or the definitions nested under the term.
pub(super) fn definition_list(text: &str, at: usize) -> Option<Fix> {
    // Groups of (range, term, definitions), each definition with its continuation lines.
    let mut groups: Vec<(Range<usize>, &str, Vec<String>)> = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let range = start..start + line.trim_end().len();
        start += line.len();
        let body = line.trim();
        match groups.last_mut() {
            _ if body.is_empty() => continue,
            Some((r, _, defs)) if line.starts_with(':') => {
                defs.push(body[1..].trim().to_owned());
                r.end = range.end;
            }
            Some((r, _, defs)) if line.starts_with([' ', '\t']) && !defs.is_empty() => {
                let last = defs.last_mut()?;
                last.push(' ');
                last.push_str(body);
                r.end = range.end;
            }
            _ if line.starts_with(':') => return None,
            _ => groups.push((range, body, Vec::new())),
        }
    }
    let (range, term, defs) = groups.into_iter().find(|(r, _, _)| r.contains(&at))?;
    let text = match &defs[..] {
        [] => return None,
        [def] => format!("- **{term}**: {def}"),
        defs => {
            let items: Vec<_> = defs.iter().map(|d| format!("  - {d}")).collect();
            format!("- **{term}**\n{}", items.join("\n"))
        }
    };
    Some(Fix {
        label: "Write as a list".into(),
        range,
        text,
    })
}

/// A code block q2 rejects, in block `text` read as `node`, fenced as q2 reads it:
/// indented code in a fence, and a fence's info words as attributes.
pub(super) fn code_block(text: &str, node: &Node) -> Option<Fix> {
    let Kind::CodeBlock { value, .. } = &node.kind else {
        return None;
    };
    // From its line's start: an indented block's range starts after the indent.
    let start = text[..node.range.start].rfind('\n').map_or(0, |i| i + 1);
    let source = &text[start..node.range.end];
    if !source.trim_start().starts_with(['`', '~']) {
        let value = if value.ends_with('\n') {
            value.clone()
        } else {
            format!("{value}\n")
        };
        return Some(Fix {
            label: "Write as a fenced code block".into(),
            range: start..start + source.trim_end().len(),
            text: format!("```\n{value}```"),
        });
    }
    let first = source.lines().next()?;
    let indent = first.len() - first.trim_start().len();
    let fence_end = indent
        + first[indent..]
            .find(|c: char| c != first[indent..].chars().next().unwrap_or('`'))
            .unwrap_or(first.len() - indent);
    let info = first[fence_end..].trim();
    if info.starts_with('{') || !info.contains(char::is_whitespace) {
        return None;
    }
    // Classes first: q2 rejects a class after a key-value pair (Q-2-3).
    let (pairs, classes): (Vec<_>, Vec<_>) = words(info).into_iter().partition(|w| w.contains('='));
    let attrs: Vec<_> = classes
        .iter()
        .map(|w| format!(".{w}"))
        .chain(pairs.iter().map(|w| w.to_string()))
        .collect();
    Some(Fix {
        label: "Write the info as attributes".into(),
        range: start..start + first.len(),
        text: format!("{}{{{}}}", &first[..fence_end], attrs.join(" ")),
    })
}

/// `s` split at white space outside double quotes.
fn words(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut quoted) = (None, false);
    for (i, c) in s.char_indices() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                out.extend(start.take().map(|s0| &s[s0..i]));
                continue;
            }
            _ => {}
        }
        start.get_or_insert(i);
    }
    out.extend(start.map(|s0| &s[s0..]));
    out
}
