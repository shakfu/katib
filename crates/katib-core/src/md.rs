//! A markdown tree with source byte ranges, built from pulldown-cmark events, and
//! `Issue`s: where q2 reads a note otherwise than CommonMark, with rewrites (`Fix`).
//!
//! pulldown-cmark over markdown-rs: 0.20 ms against 6.90 ms on a 32 KiB note,
//! and the editor re-parses on every keystroke (docs/dev/editor-spike.md).

mod fix;

use std::ops::Range;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, LinkType, Options, Parser, Tag};

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub kind: Kind,
    /// Source bytes, markup included. Block ranges exclude trailing whitespace.
    pub range: Range<usize>,
    pub children: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Paragraph,
    Heading(u8),
    Blockquote,
    List {
        start: Option<u64>,
    },
    Item {
        checked: Option<bool>,
        /// Whether the item's text is in paragraphs (a loose list).
        spread: bool,
    },
    CodeBlock {
        lang: Option<String>,
        value: String,
    },
    Rule,
    FrontMatter,
    /// A GFM table: its head (one row of cells), then its body rows.
    Table {
        aligns: Vec<Align>,
    },
    TableHead,
    TableRow,
    /// Holds inlines, as a paragraph does.
    TableCell,
    /// A block with no variant here: HTML, footnote definitions.
    Other,
    /// Adjacent text and soft breaks, merged; the value has escapes resolved.
    Text(String),
    Emphasis,
    Strong,
    Strikethrough,
    Link {
        url: String,
    },
    Image {
        url: String,
        alt: String,
    },
    Code(String),
    Break,
    /// An inline with no variant here (HTML, footnote references), shown as source.
    Raw,
}

/// A table column's alignment, from its delimiter row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

impl Kind {
    fn is_inline(&self) -> bool {
        matches!(
            self,
            Kind::Text(_)
                | Kind::Emphasis
                | Kind::Strong
                | Kind::Strikethrough
                | Kind::Link { .. }
                | Kind::Image { .. }
                | Kind::Code(_)
                | Kind::Break
                | Kind::Raw
        )
    }
}

impl Node {
    fn new(kind: Kind, range: Range<usize>) -> Self {
        Self {
            kind,
            range,
            children: Vec::new(),
        }
    }

    /// The text a reader sees, without markup.
    pub fn plain_text(&self) -> String {
        match &self.kind {
            Kind::Text(v) | Kind::Code(v) => v.clone(),
            Kind::Image { alt, .. } => alt.clone(),
            _ => self.children.iter().map(Node::plain_text).collect(),
        }
    }
}

/// Source bytes q2 rejects (`error`: a q2 render of the note fails) or warns about.
#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub range: Range<usize>,
    pub error: bool,
    /// q2's title for it, and its code if it has one.
    pub message: String,
    pub fix: Option<Fix>,
}

/// A rewrite of an issue's source into what q2 reads as meant: `range` becomes `text`.
#[derive(Clone, Debug, PartialEq)]
pub struct Fix {
    /// What the rewrite does, as a command.
    pub label: String,
    pub range: Range<usize>,
    pub text: String,
}

/// Where q2 reads `source` otherwise than CommonMark and reports nothing: an underlined
/// (setext) heading, a reference link, and a link definition. Pandoc, which exports Docx
/// and PDF, reads each as CommonMark does.
pub fn issues(source: &str) -> Vec<Issue> {
    let defs = link_definitions(source);
    let mut used = Vec::new();
    let mut out = Vec::new();
    commonmark_only(source, &parse(source), &defs, &mut used, &mut out);
    for def in defs {
        let range = def.range.start..def.range.start + source[def.range.clone()].trim_end().len();
        out.push(Issue {
            range: range.clone(),
            error: false,
            message: "q2 does not read link definitions: it shows this as text (Q-2-45)".into(),
            fix: (!used.contains(&def.label)).then(|| fix::delete_definition(source, range)),
        });
    }
    out.sort_by_key(|i| i.range.start);
    out
}

fn commonmark_only(
    source: &str,
    nodes: &[Node],
    defs: &[LinkDefinition],
    used: &mut Vec<String>,
    out: &mut Vec<Issue>,
) {
    for node in nodes {
        let text = &source[node.range.clone()];
        // pulldown-cmark leaves a collapsed link's `[]` out of its range.
        let collapsed = source[node.range.end..].starts_with("[]");
        let issue = match node.kind {
            Kind::Heading(_) if !text.trim_start().starts_with('#') => Some((
                "q2 reads this as a paragraph: it reads only # headings",
                fix::setext(source, node.range.clone()),
                node.range.clone(),
            )),
            // `[a](b)` ends with `)`, an autolink with `>`; `[a][b]`, `[a][]` and `[a]` with `]`.
            Kind::Link { .. } | Kind::Image { .. } if text.ends_with(']') => {
                if let Some((_, _, name)) = fix::reference_parts(text) {
                    used.push(fix::label(name));
                }
                let range = node.range.start..node.range.end + if collapsed { 2 } else { 0 };
                Some((
                    "q2 does not read reference links; write [text](url) (Q-2-45)",
                    fix::reference_link(source, node.range.clone(), defs).map(|f| Fix {
                        range: range.clone(),
                        ..f
                    }),
                    range,
                ))
            }
            _ => None,
        };
        match issue {
            Some((message, fix, range)) => out.push(Issue {
                range,
                error: false,
                message: message.into(),
                fix,
            }),
            None => commonmark_only(source, &node.children, defs, used, out),
        }
    }
}

/// A rewrite for what q2 reports at `at` with `code`, if one is known: a definition list
/// (Q-2-54) as a list, indented code (Q-2-59) in a fence, and a fence's info words, a
/// parse error with no code, as attributes.
pub fn q2_fix(source: &str, at: usize, code: Option<&str>) -> Option<Fix> {
    let top = parse(source);
    match code {
        Some("Q-2-54") => {
            let block = top.iter().find(|n| n.range.contains(&at))?;
            let start = block.range.start;
            let f = fix::definition_list(&source[block.range.clone()], at - start)?;
            Some(Fix {
                range: f.range.start + start..f.range.end + start,
                ..f
            })
        }
        Some("Q-2-59") | None => {
            fn find(nodes: &[Node], at: usize) -> Option<&Node> {
                nodes.iter().find_map(|n| match n.kind {
                    Kind::CodeBlock { .. } if n.range.contains(&at) => Some(n),
                    _ => find(&n.children, at),
                })
            }
            // q2 points at an indented block's line start; its range starts after the indent.
            let node = find(&top, at).or_else(|| find(&top, at + 4))?;
            fix::code_block(source, node)
        }
        _ => None,
    }
}

/// `issues` of text `old` where they still stand in `new`: those before the bytes that
/// differ keep their place, those after move with them, and those across are dropped.
pub fn remap(old: &str, new: &str, issues: &[Issue]) -> Vec<Issue> {
    let pre = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let max = old.len().min(new.len()) - pre;
    let suf = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take(max)
        .take_while(|(a, b)| a == b)
        .count();
    let (old_end, new_end) = (old.len() - suf, new.len() - suf);
    let shift = |r: &Range<usize>| -> Option<Range<usize>> {
        if r.end <= pre {
            Some(r.clone())
        } else if r.start >= old_end {
            Some(r.start - old_end + new_end..r.end - old_end + new_end)
        } else {
            None
        }
    };
    issues
        .iter()
        .filter_map(|i| {
            let fix = match &i.fix {
                Some(f) => Some(Fix {
                    range: shift(&f.range)?,
                    ..f.clone()
                }),
                None => None,
            };
            Some(Issue {
                range: shift(&i.range)?,
                fix,
                ..i.clone()
            })
        })
        .collect()
}

/// `source` with every fix applied: those of `q2`, issues q2 reported for this text, and
/// those of `issues`, repeated while they remain: a link definition can be deleted only
/// once no reference link uses it.
pub fn fix_all(source: &str, q2: &[Issue]) -> String {
    let mut text = source.to_owned();
    let mut fixes: Vec<Fix> = q2.iter().filter_map(|i| i.fix.clone()).collect();
    // Each pass fixes at least one issue; the bound guards against a fix that recurs.
    for _ in 0..8 {
        fixes.extend(issues(&text).into_iter().filter_map(|i| i.fix));
        fixes.sort_by_key(|f| f.range.start);
        fixes.dedup_by(|later, kept| later.range.start < kept.range.end);
        if fixes.is_empty() {
            break;
        }
        for fix in fixes.iter().rev() {
            text.replace_range(fix.range.clone(), &fix.text);
            // Deleting adjacent definitions together can leave two blank lines.
            let at = fix.range.start;
            if fix.text.is_empty() && text[..at].ends_with("\n\n") && text[at..].starts_with('\n') {
                text.remove(at);
            }
        }
        fixes.clear();
    }
    text
}

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
}

/// A link reference definition (`[label]: dest "title"`).
struct LinkDefinition {
    /// Lower case, with runs of white space as one space, as labels match.
    label: String,
    range: Range<usize>,
    dest: String,
    title: Option<String>,
}

/// `source`'s link reference definitions, in order.
fn link_definitions(source: &str) -> Vec<LinkDefinition> {
    let parser = Parser::new_ext(source, options());
    let mut out: Vec<_> = parser
        .reference_definitions()
        .iter()
        .map(|(label, d)| LinkDefinition {
            label: fix::label(label),
            range: d.span.clone(),
            dest: d.dest.to_string(),
            title: d.title.as_ref().map(|t| t.to_string()),
        })
        .collect();
    out.sort_by_key(|d| d.range.start);
    out
}

/// Parse `source` into its top-level blocks. GFM tables, strikethrough, task
/// lists and footnotes are on, as is YAML front matter.
pub fn parse(source: &str) -> Vec<Node> {
    let mut stack = vec![Node::new(Kind::Other, 0..source.len())];
    for (event, range) in Parser::new_ext(source, options()).into_offset_iter() {
        let leaf = match event {
            Event::Start(tag) => {
                stack.push(Node::new(kind(tag), range));
                continue;
            }
            Event::End(_) => {
                let node = stack.pop().expect("events nest");
                let node = finish(node, source);
                stack.last_mut().expect("root stays").children.push(node);
                continue;
            }
            Event::Text(t) => {
                push_text(stack.last_mut().expect("root stays"), &t, range);
                continue;
            }
            Event::SoftBreak => {
                push_text(stack.last_mut().expect("root stays"), "\n", range);
                continue;
            }
            Event::TaskListMarker(checked) => {
                if let Some(Kind::Item { checked: c, .. }) = stack
                    .iter_mut()
                    .rev()
                    .map(|n| &mut n.kind)
                    .find(|k| matches!(k, Kind::Item { .. }))
                {
                    *c = Some(checked);
                }
                continue;
            }
            Event::Code(t) => Node::new(Kind::Code(t.into_string()), range),
            Event::HardBreak => Node::new(Kind::Break, range),
            Event::Rule => Node::new(Kind::Rule, trim_end(source, range)),
            Event::Html(_)
            | Event::InlineHtml(_)
            | Event::FootnoteReference(_)
            | Event::InlineMath(_)
            | Event::DisplayMath(_) => Node::new(Kind::Raw, range),
        };
        stack.last_mut().expect("root stays").children.push(leaf);
    }
    stack.pop().map(|root| root.children).unwrap_or_default()
}

fn kind(tag: Tag) -> Kind {
    match tag {
        Tag::Paragraph => Kind::Paragraph,
        Tag::Heading { level, .. } => Kind::Heading(level as u8),
        Tag::BlockQuote(_) => Kind::Blockquote,
        Tag::CodeBlock(code) => Kind::CodeBlock {
            lang: match code {
                CodeBlockKind::Fenced(info) => info.split_whitespace().next().map(str::to_owned),
                CodeBlockKind::Indented => None,
            },
            value: String::new(),
        },
        Tag::List(start) => Kind::List { start },
        Tag::Item => Kind::Item {
            checked: None,
            spread: false,
        },
        Tag::Emphasis => Kind::Emphasis,
        Tag::Strong => Kind::Strong,
        Tag::Strikethrough => Kind::Strikethrough,
        Tag::Link {
            link_type,
            dest_url,
            ..
        } => Kind::Link {
            // pulldown-cmark drops the scheme of `<a@b.c>`; restore it so it reads as external.
            url: match link_type {
                LinkType::Email => format!("mailto:{dest_url}"),
                _ => dest_url.into_string(),
            },
        },
        Tag::Image { dest_url, .. } => Kind::Image {
            url: dest_url.into_string(),
            alt: String::new(),
        },
        Tag::MetadataBlock(_) => Kind::FrontMatter,
        Tag::Table(aligns) => Kind::Table {
            aligns: aligns
                .into_iter()
                .map(|a| match a {
                    Alignment::None => Align::None,
                    Alignment::Left => Align::Left,
                    Alignment::Center => Align::Center,
                    Alignment::Right => Align::Right,
                })
                .collect(),
        },
        Tag::TableHead => Kind::TableHead,
        Tag::TableRow => Kind::TableRow,
        Tag::TableCell => Kind::TableCell,
        Tag::Superscript | Tag::Subscript => Kind::Raw,
        Tag::HtmlBlock
        | Tag::FootnoteDefinition(_)
        | Tag::DefinitionList
        | Tag::DefinitionListTitle
        | Tag::DefinitionListDefinition => Kind::Other,
    }
}

/// Merge text into a preceding text node, as markdown-rs and CommonMark's AST do.
fn push_text(parent: &mut Node, text: &str, range: Range<usize>) {
    if let Some(Node {
        kind: Kind::Text(value),
        range: r,
        ..
    }) = parent.children.last_mut()
    {
        value.push_str(text);
        r.end = range.end;
    } else {
        parent
            .children
            .push(Node::new(Kind::Text(text.to_owned()), range));
    }
}

fn finish(mut node: Node, source: &str) -> Node {
    match &mut node.kind {
        Kind::CodeBlock { value, .. } => {
            *value = std::mem::take(&mut node.children)
                .iter()
                .map(Node::plain_text)
                .collect();
        }
        Kind::Image { alt, .. } => {
            *alt = std::mem::take(&mut node.children)
                .iter()
                .map(Node::plain_text)
                .collect();
        }
        Kind::FrontMatter => node.children.clear(),
        Kind::Item { spread, .. } => {
            *spread = node.children.iter().any(|c| c.kind == Kind::Paragraph);
            node.children = wrap_inlines(std::mem::take(&mut node.children));
        }
        _ => {}
    }
    if !node.kind.is_inline() {
        node.range = trim_end(source, node.range);
    }
    node
}

/// A tight list item holds inlines directly; wrap each run in a paragraph.
fn wrap_inlines(children: Vec<Node>) -> Vec<Node> {
    let mut out: Vec<Node> = Vec::new();
    let mut open = false;
    for child in children {
        if !child.kind.is_inline() {
            open = false;
            out.push(child);
            continue;
        }
        match out.last_mut() {
            Some(para) if open => {
                para.range.end = child.range.end;
                para.children.push(child);
            }
            _ => {
                let mut para = Node::new(Kind::Paragraph, child.range.clone());
                para.children.push(child);
                out.push(para);
                open = true;
            }
        }
    }
    out
}

fn trim_end(source: &str, range: Range<usize>) -> Range<usize> {
    let end = range.start + source[range.clone()].trim_end().len();
    range.start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_commonmark_reads_and_q2_does_not_is_marked() {
        for text in ["Title\n=====\n", "Title\n-----\n", "> Title\n> =====\n"] {
            let i = issues(text);
            assert_eq!(i.len(), 1, "{text:?}");
            assert!(i[0].message.contains("# headings"));
        }
        assert!(issues("# Title\n").is_empty());
        // A reference link, in each form, and its definition, here in a quote; not an
        // inline link or autolink.
        let text =
            "[a][r], [r][], [r], ![i][r], [c](u) <https://x.org>\n\n> [r]: https://r.org \"T\"\n";
        let i = issues(text);
        let marked: Vec<_> = i.iter().map(|i| &text[i.range.clone()]).collect();
        assert_eq!(
            marked,
            [
                "[a][r]",
                "[r][]",
                "[r]",
                "![i][r]",
                "[r]: https://r.org \"T\""
            ]
        );
        assert!(i[4].message.contains("link definitions"));
    }

    /// What `q2 lsp` reports, as `crate::q2::issues` passes it on: `(byte, code)`.
    fn q2_issue(text: &str, at: usize, code: Option<&str>) -> Issue {
        Issue {
            range: at..at + 1,
            error: true,
            message: String::new(),
            fix: q2_fix(text, at, code),
        }
    }

    #[test]
    fn fixes_rewrite_into_what_q2_reads() {
        let text = concat!(
            "Title\n=====\n\n",
            "Two\nlines\n---\n\n",
            "> Quoted\n> ===\n\n",
            "[a][r], [r][], ![i][R] and [x][s].\n\n",
            "[r]: https://r.org \"A \\\"T\\\"\"\n",
            "[s]: <a b.png>\n\n",
            "Term\n: one\n\n",
            "Many\n: a\n: b\n  more\n\n",
            "    let x = 1;\n    x\n\n",
            "```python title=\"a b.py\" numbered\nx\n```\n",
        );
        let fixes = |issues: &[Issue]| -> Vec<_> {
            issues
                .iter()
                .map(|i| {
                    i.fix
                        .as_ref()
                        .map(|f| (text[f.range.clone()].to_owned(), f.text.clone()))
                })
                .collect()
        };
        let own = |s: &str, t: &str| Some((s.to_owned(), t.to_owned()));
        assert_eq!(
            fixes(&issues(text)),
            [
                own("Title\n=====", "# Title"),
                own("Two\nlines\n---", "## Two lines"),
                // In a quote, the rewrite would drop the `>`.
                None,
                own("[a][r]", "[a](https://r.org \"A \\\"T\\\"\")"),
                own("[r][]", "[r](https://r.org \"A \\\"T\\\"\")"),
                own("![i][R]", "![i](https://r.org \"A \\\"T\\\"\")"),
                own("[x][s]", "[x](<a b.png>)"),
                // Links use both definitions still.
                None,
                None,
            ]
        );
        // Where q2 points: a definition (Q-2-54), an indented block's line start (Q-2-59),
        // and the space after a fence's first info word (a parse error with no code).
        let at = |s: &str| text.find(s).unwrap();
        let q2 = [
            q2_issue(text, at(": one"), Some("Q-2-54")),
            q2_issue(text, at(": b"), Some("Q-2-54")),
            q2_issue(text, at("    let"), Some("Q-2-59")),
            q2_issue(text, at(" title="), None),
            q2_issue(text, 0, Some("Q-2-11")),
        ];
        assert_eq!(
            fixes(&q2),
            [
                own("Term\n: one", "- **Term**: one"),
                own("Many\n: a\n: b\n  more", "- **Many**\n  - a\n  - b more"),
                own("    let x = 1;\n    x", "```\nlet x = 1;\nx\n```"),
                own(
                    "```python title=\"a b.py\" numbered",
                    "```{.python .numbered title=\"a b.py\"}"
                ),
                None,
            ]
        );
        // Applied together, then the unused definitions deleted, nothing is left to mark
        // but the quoted heading.
        let fixed = fix_all(text, &q2);
        let left: Vec<_> = issues(&fixed)
            .iter()
            .map(|i| fixed[i.range.clone()].to_owned())
            .collect();
        assert_eq!(left, ["Quoted\n> ==="], "{fixed}");
        assert!(
            !fixed.contains("[r]:") && !fixed.contains("[s]:"),
            "{fixed}"
        );
        assert!(
            fixed.contains("[x](<a b.png>).\n\n- **Term**: one\n\n- **Many**"),
            "{fixed}"
        );
        assert!(
            fixed.ends_with(
                "```\nlet x = 1;\nx\n```\n\n```{.python .numbered title=\"a b.py\"}\nx\n```\n"
            ),
            "{fixed}"
        );
    }

    #[test]
    fn marks_move_with_an_edit_before_them_and_drop_across_it() {
        let old = "aa **b\n\ncc \"d\n";
        let mark = |s: &str, text: &str| {
            let at = text.find(s).unwrap();
            Issue {
                range: at..at + s.len(),
                error: true,
                message: s.into(),
                fix: Some(Fix {
                    label: String::new(),
                    range: at..at + s.len(),
                    text: String::new(),
                }),
            }
        };
        let marks = [mark("**", old), mark("\"", old)];
        let ranges = |new: &str| -> Vec<_> {
            remap(old, new, &marks)
                .iter()
                .map(|i| {
                    (
                        new[i.range.clone()].to_owned(),
                        i.fix.as_ref().unwrap().range.clone() == i.range,
                    )
                })
                .collect()
        };
        // Typing before both moves both; typing between keeps the first; typing in one drops it.
        assert_eq!(
            ranges("xaa **b\n\ncc \"d\n"),
            [("**".into(), true), ("\"".into(), true)]
        );
        assert_eq!(
            ranges("aa **b\n\nxcc \"d\n"),
            [("**".into(), true), ("\"".into(), true)]
        );
        assert_eq!(ranges("aa *x*b\n\ncc \"d\n"), [("\"".into(), true)]);
        assert_eq!(ranges(old).len(), 2);
        assert!(remap(old, "", &marks).is_empty());
    }

    fn shape(nodes: &[Node], source: &str) -> Vec<String> {
        nodes
            .iter()
            .map(|n| format!("{:?} {:?}", n.kind, &source[n.range.clone()]))
            .collect()
    }

    #[test]
    fn block_ranges_exclude_trailing_newlines() {
        let s = "# T\n\npara\nnext\n\n- a\n- b\n\n\n";
        let nodes = parse(s);
        assert_eq!(
            nodes
                .iter()
                .map(|n| &s[n.range.clone()])
                .collect::<Vec<_>>(),
            ["# T", "para\nnext", "- a\n- b"]
        );
    }

    #[test]
    fn text_merges_across_brackets_escapes_and_soft_breaks() {
        let s = "a [[Page]] \\*b\nc";
        let para = &parse(s)[0];
        assert_eq!(
            shape(&para.children, s),
            [r#"Text("a [[Page]] *b\nc") "a [[Page]] \\*b\nc""#]
        );
    }

    #[test]
    fn tight_items_get_paragraphs() {
        let s = "- [x] done *now*\n- b\n";
        let list = &parse(s)[0];
        let item = &list.children[0];
        assert_eq!(
            item.kind,
            Kind::Item {
                checked: Some(true),
                spread: false
            }
        );
        assert_eq!(shape(&item.children, s), [r#"Paragraph "done *now*""#]);
    }

    #[test]
    fn code_block_value_and_lang() {
        let s = "```rust title\nlet a;\n```\n";
        assert_eq!(
            parse(s)[0].kind,
            Kind::CodeBlock {
                lang: Some("rust".into()),
                value: "let a;\n".into()
            }
        );
    }

    #[test]
    fn tables_have_aligned_columns_and_inline_cells() {
        let s = "| a | *b* |\n|:-|-:|\n| [[c]] | d |\n";
        let table = &parse(s)[0];
        assert_eq!(
            table.kind,
            Kind::Table {
                aligns: vec![Align::Left, Align::Right]
            }
        );
        let rows: Vec<Vec<String>> = table
            .children
            .iter()
            .map(|row| {
                row.children
                    .iter()
                    .map(|cell| format!("{:?} {}", cell.kind, s[cell.range.clone()].trim()))
                    .collect()
            })
            .collect();
        assert_eq!(
            rows,
            [
                ["TableCell a", "TableCell *b*"],
                ["TableCell [[c]]", "TableCell d"]
            ]
        );
        assert_eq!(table.children[0].kind, Kind::TableHead);
        assert_eq!(table.children[1].kind, Kind::TableRow);
        assert_eq!(
            table.children[0].children[1].children[0].kind,
            Kind::Emphasis
        );
    }

    #[test]
    fn email_autolink_has_mailto() {
        let para = &parse("<a@b.c>")[0];
        assert_eq!(
            para.children[0].kind,
            Kind::Link {
                url: "mailto:a@b.c".into()
            }
        );
    }
}
