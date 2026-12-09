//! Quarto markdown to `Node`s with q2's parser (`pampa`), one top-level block at a time.
//!
//! pulldown-cmark splits the text into top-level blocks, with each closed fenced div
//! (`:::`) one block. q2's own grammar (`tree-sitter-qmd`) does not recover from a syntax
//! error: every block after one is mis-read, which while typing is most keystrokes.
//! `pampa` parses each block alone, and the result is kept by the block's text, so an
//! edit re-parses only the blocks it touches. A block `pampa` rejects is read by
//! pulldown-cmark. docs/dev/q2-integration.md has the measurements.

use std::{cell::RefCell, collections::HashMap, ops::Range};

use pampa::pandoc::{Alignment, Block, Inline, Inlines};
use quarto_error_reporting::{DiagnosticKind, DiagnosticMessage};
use quarto_source_map::SourceInfo;
use tree_sitter_qmd::MarkdownParser;

use super::{Align, Fix, Issue, Kind, LinkDefinition, Node, Parsed, fix, push_text, trim_end};

/// Blocks kept by text; dropped whole past this many, as an edit leaves old ones behind.
const CACHE_MAX: usize = 4096;

/// Warnings for what q2 renders as written: raw HTML.
const UNMARKED: [&str; 1] = ["Q-2-9"];

#[derive(Default)]
struct State {
    /// For list items' ranges, which `pampa` does not give.
    parser: MarkdownParser,
    /// Each block's reading by its text, with ranges from the block's start.
    blocks: HashMap<String, Parsed>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

pub(super) fn parse(source: &str) -> Parsed {
    let top = super::parse(source);
    let mut out = Parsed::default();
    let defs = super::link_definitions(source);
    let mut used = Vec::new();
    commonmark_only(source, &top, &defs, &mut used, &mut out.issues);
    for def in defs {
        let range = def.range.start..def.range.start + source[def.range.clone()].trim_end().len();
        out.issues.push(Issue {
            range: range.clone(),
            error: false,
            message: "q2 does not read link definitions: it shows this as text (Q-2-45)".into(),
            fix: (!used.contains(&def.label)).then(|| fix::delete_definition(source, range)),
        });
    }
    STATE.with_borrow_mut(|state| {
        if state.blocks.len() > CACHE_MAX {
            state.blocks.clear();
        }
        for block in blocks(source, &top) {
            let range = match block {
                Piece::FrontMatter(node) => {
                    out.nodes.push(node.clone());
                    continue;
                }
                Piece::Text(range) => range,
            };
            let text = &source[range.clone()];
            let parsed = match state.blocks.get(text) {
                Some(parsed) => parsed,
                None => {
                    let parsed = convert(text, &mut state.parser);
                    state.blocks.entry(text.to_owned()).or_insert(parsed)
                }
            };
            let by = range.start;
            out.nodes
                .extend(parsed.nodes.iter().cloned().map(|n| n.shifted(by)));
            out.issues
                .extend(parsed.issues.iter().map(|i| i.shifted(by)));
        }
    });
    out
}

/// Mark what CommonMark reads and q2 reads otherwise, with no diagnostic from q2: an
/// underlined (setext) heading, and a reference link (its definition is marked in
/// `parse`). Pandoc, which exports Docx and
/// PDF, reads both as CommonMark does.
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

enum Piece<'a> {
    FrontMatter(&'a Node),
    /// Whole lines, newline included.
    Text(Range<usize>),
}

/// The top-level blocks of `source`, from its pulldown-cmark blocks `top`: each one's
/// whole lines, with blocks that share a line, or a closed fenced div's blocks, joined.
fn blocks<'a>(source: &str, top: &'a [Node]) -> Vec<Piece<'a>> {
    let line_start = |o: usize| source[..o].rfind('\n').map_or(0, |i| i + 1);
    let line_end = |o: usize| source[o..].find('\n').map_or(source.len(), |i| o + i + 1);
    let mut out = Vec::new();
    // How deep in fenced divs, and the open div's blocks apart.
    let mut depth = 0usize;
    let mut open = Vec::new();
    for node in top {
        if node.kind == Kind::FrontMatter {
            out.push(Piece::FrontMatter(node));
            continue;
        }
        let end = node.range.end.max(node.range.start + 1) - 1;
        let range = line_start(node.range.start)..line_end(end);
        let joins = depth > 0 || matches!(out.last(), Some(Piece::Text(l)) if range.start < l.end);
        match out.last_mut() {
            Some(Piece::Text(last)) if joins => last.end = last.end.max(range.end),
            _ => out.push(Piece::Text(range.clone())),
        }
        let was = depth;
        if !matches!(node.kind, Kind::CodeBlock { .. }) {
            for line in source[range.clone()].lines() {
                let colons = line.len() - line.trim_start_matches(':').len();
                if colons >= 3 && line[colons..].trim().is_empty() {
                    depth = depth.saturating_sub(1);
                } else if colons >= 3 {
                    depth += 1;
                }
            }
        }
        match out.last() {
            Some(Piece::Text(group)) if was == 0 => open = vec![group.clone()],
            _ => open.push(range),
        }
    }
    // A div still open at the end is being typed: its blocks stay apart.
    if depth > 0 {
        out.pop();
        out.extend(open.into_iter().map(Piece::Text));
    }
    out
}

/// One top-level block's reading, with ranges from its start.
fn convert(text: &str, parser: &mut MarkdownParser) -> Parsed {
    // pampa reads a missing final newline as present; its ranges may reach it.
    let lined = if text.ends_with('\n') {
        text.to_owned()
    } else {
        format!("{text}\n")
    };
    let read = |text: &str| {
        pampa::readers::qmd::read(text.as_bytes(), false, "", &mut std::io::sink(), true, None)
    };
    let fallback = |issues| Parsed {
        nodes: super::parse(text),
        issues,
    };
    let message = |d: &DiagnosticMessage| match &d.code {
        Some(code) => format!("{} ({code})", d.title),
        None => d.title.clone(),
    };
    let diagnostics = match read(&lined) {
        Ok((doc, _, diagnostics)) => (doc, diagnostics),
        Err(diagnostics) => {
            // An error unless export, which escapes lone quotes, renders it.
            let repaired =
                crate::export::q2_escape_quotes(&lined).is_some_and(|t| read(&t).is_ok());
            let range = trim_end(text, 0..text.len());
            let mut parsed = fallback(Vec::new());
            let fix = match &parsed.nodes[..] {
                [node] => fix::code_block(text, node),
                _ => None,
            };
            parsed
                .issues
                .extend((!repaired && !range.is_empty()).then(|| Issue {
                    range,
                    error: true,
                    message: format!(
                        "q2 cannot read this block: {}",
                        diagnostics.first().map(message).unwrap_or_default()
                    ),
                    fix,
                }));
            return parsed;
        }
    };
    let (doc, diagnostics) = diagnostics;
    let marked = |d: &&DiagnosticMessage| !d.code.as_deref().is_some_and(|c| UNMARKED.contains(&c));
    let issues: Vec<Issue> = diagnostics
        .iter()
        .filter(|d| d.kind == DiagnosticKind::Warning)
        .filter(marked)
        .filter_map(|d| {
            let r = range(d.location.as_ref()?)?;
            let range = trim_end(text, r.start.min(text.len())..r.end.min(text.len()));
            let fix = match d.code.as_deref() {
                Some("Q-2-54") => fix::definition_list(text, range.start),
                _ => None,
            };
            (!range.is_empty()).then(|| Issue {
                range,
                error: false,
                message: message(d),
                fix,
            })
        })
        .collect();
    let mut cx = Cx {
        text: &lined,
        parser,
        lists: None,
    };
    let nodes = cx.blocks(&doc.blocks);
    // Every list matched one in the tree, or the items' ranges are wrong.
    match nodes {
        Some(nodes) if cx.lists.as_ref().is_none_or(Vec::is_empty) => Parsed {
            nodes: nodes.into_iter().map(|n| n.clamped(text.len())).collect(),
            issues,
        },
        _ => fallback(issues),
    }
}

/// The item ranges of each list under `node`, in document order.
fn list_items(node: tree_sitter::Node, out: &mut Vec<Vec<Range<usize>>>) {
    let mut cursor = node.walk();
    if node.kind() == "pandoc_list" {
        out.push(
            node.children(&mut cursor)
                .filter(|c| c.kind() == "list_item")
                .map(|c| c.byte_range())
                .collect(),
        );
    }
    for child in node.children(&mut node.walk()) {
        list_items(child, out);
    }
}

struct Cx<'a> {
    text: &'a str,
    parser: &'a mut MarkdownParser,
    /// Item ranges of the lists not yet met, the next one last; read at the first list.
    lists: Option<Vec<Vec<Range<usize>>>>,
}

/// The bytes `info` stands for, if they are one range in this text.
fn range(info: &SourceInfo) -> Option<Range<usize>> {
    if let Some((_, s, e)) = info.resolve_byte_range() {
        return Some(s..e);
    }
    let runs = info.resolved_runs()?;
    Some(runs.first()?.start..runs.last()?.end)
}

impl Cx<'_> {
    fn blocks(&mut self, blocks: &[Block]) -> Option<Vec<Node>> {
        let mut out = Vec::new();
        for b in blocks {
            self.block(b, &mut out)?;
        }
        Some(out)
    }

    fn block(&mut self, block: &Block, out: &mut Vec<Node>) -> Option<()> {
        let at = range(block.source_info())?;
        let node = match block {
            Block::Paragraph(p) => self.para(&p.content, at)?,
            Block::Plain(p) => self.para(&p.content, at)?,
            Block::Header(h) => Node {
                children: self.inlines(&h.content)?,
                ..Node::new(Kind::Heading(h.level.min(6) as u8), at)
            },
            Block::BlockQuote(q) => Node {
                children: self.blocks(&q.content)?,
                ..Node::new(Kind::Blockquote, at)
            },
            Block::BulletList(l) => self.list(None, &l.content, at)?,
            Block::OrderedList(l) => self.list(Some(l.attr.0 as u64), &l.content, at)?,
            Block::CodeBlock(c) => Node::new(code_block(&self.text[at.clone()], &c.text), at),
            Block::HorizontalRule(_) => Node::new(Kind::Rule, at),
            Block::Table(t) => {
                let aligns = t.colspec.iter().map(|(a, _)| align(a)).collect();
                let mut rows = Vec::new();
                if let Some(head) = t.head.rows.first() {
                    rows.push(self.row(Kind::TableHead, head)?);
                }
                for body in &t.bodies {
                    for row in body.head.iter().chain(&body.body) {
                        rows.push(self.row(Kind::TableRow, row)?);
                    }
                }
                Node {
                    children: rows,
                    ..Node::new(Kind::Table { aligns }, at)
                }
            }
            // A lone image: a paragraph holding it, as CommonMark has it.
            Block::Figure(f) => {
                for b in &f.content {
                    self.block(b, out)?;
                }
                return Some(());
            }
            Block::Div(d) => Node {
                children: self.blocks(&d.content)?,
                ..Node::new(
                    Kind::Div {
                        classes: d.attr.1.clone(),
                        attrs: d
                            .attr
                            .2
                            .iter()
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect(),
                    },
                    at,
                )
            },
            _ => Node::new(Kind::Other, at),
        };
        out.push(node.trimmed(self.text));
        Some(())
    }

    fn para(&mut self, inlines: &Inlines, at: Range<usize>) -> Option<Node> {
        Some(Node {
            children: self.inlines(inlines)?,
            ..Node::new(Kind::Paragraph, at)
        })
    }

    fn row(&mut self, kind: Kind, row: &pampa::pandoc::Row) -> Option<Node> {
        let mut cells = Vec::new();
        for cell in &row.cells {
            let mut inlines = Vec::new();
            for b in &cell.content {
                match b {
                    Block::Plain(p) => inlines.extend(self.inlines(&p.content)?),
                    Block::Paragraph(p) => inlines.extend(self.inlines(&p.content)?),
                    _ => return None,
                }
            }
            cells.push(Node {
                children: inlines,
                ..Node::new(Kind::TableCell, range(&cell.source_info)?)
            });
        }
        Some(Node {
            children: cells,
            ..Node::new(kind, range(&row.source_info)?)
        })
    }

    fn list(&mut self, start: Option<u64>, items: &[Vec<Block>], at: Range<usize>) -> Option<Node> {
        let lists = match &mut self.lists {
            Some(lists) => lists,
            None => {
                let tree = self.parser.parse(self.text.as_bytes(), None)?;
                let mut lists = Vec::new();
                list_items(tree.block_tree().root_node(), &mut lists);
                lists.reverse();
                self.lists.insert(lists)
            }
        };
        let ranges = lists.pop()?;
        if ranges.len() != items.len() {
            return None;
        }
        let mut children = Vec::new();
        for (blocks, item_at) in items.iter().zip(ranges) {
            let checked = task(blocks);
            let spread = blocks.iter().any(|b| matches!(b, Block::Paragraph(_)));
            let mut nodes = self.blocks(blocks)?;
            if checked.is_some()
                && let Some(first) = nodes.first_mut()
            {
                strip_box(first);
            }
            children.push(Node {
                children: nodes,
                ..Node::new(Kind::Item { checked, spread }, item_at).trimmed(self.text)
            });
        }
        Some(Node {
            children,
            ..Node::new(Kind::List { start }, at)
        })
    }

    fn inlines(&mut self, inlines: &Inlines) -> Option<Vec<Node>> {
        let mut out = Node::new(Kind::Other, 0..0);
        for i in inlines {
            self.inline(i, &mut out)?;
        }
        Some(out.children)
    }

    fn inline(&mut self, inline: &Inline, out: &mut Node) -> Option<()> {
        let at = range(inline.source_info())?;
        let source = &self.text[at.clone()];
        let wrap = |kind, cx: &mut Self, content: &Inlines| -> Option<Node> {
            Some(Node {
                children: cx.inlines(content)?,
                ..Node::new(kind, at.clone())
            })
        };
        let node = match inline {
            // The parser's text where it is the source's (escapes and entities resolved);
            // else the source, so typographic quotes and dashes do not move the caret.
            Inline::Str(s) => {
                let value = if subsequence(&s.text, source) {
                    &s.text
                } else {
                    source
                };
                push_text(out, value, at);
                return Some(());
            }
            Inline::Space(_) => {
                push_text(out, source, at);
                return Some(());
            }
            Inline::SoftBreak(_) => {
                push_text(out, "\n", at);
                return Some(());
            }
            // Quotes and attribute-less brackets (`[[note]]`, `[a][b]` with no
            // definition) are text, as written.
            Inline::Quoted(q) => return self.transparent(&q.content, at, out),
            Inline::Span(s)
                if s.attr.0.is_empty() && s.attr.1.is_empty() && s.attr.2.is_empty() =>
            {
                return self.transparent(&s.content, at, out);
            }
            Inline::Span(s) => match s.attr.1.iter().map(String::as_str).find_map(span_kind) {
                Some(Kind::Raw) => Node::new(Kind::Raw, at),
                Some(kind) => wrap(kind, self, &s.content)?,
                None => wrap(Kind::Span, self, &s.content)?,
            },
            Inline::Underline(u) => wrap(Kind::Underline, self, &u.content)?,
            Inline::SmallCaps(s) => wrap(Kind::Span, self, &s.content)?,
            // Replaced when q2 renders: drawn as the code it is.
            Inline::Shortcode(_) => Node::new(Kind::Code(source.to_owned()), at),
            // A citation or cross-reference, drawn as written and styled as a link.
            Inline::Cite(c) => Node {
                children: vec![Node::new(Kind::Text(source.to_owned()), at.clone())],
                ..Node::new(
                    Kind::Link {
                        url: c
                            .citations
                            .first()
                            .map(|c| format!("#{}", c.id))
                            .unwrap_or_default(),
                    },
                    at,
                )
            },
            Inline::Emph(e) => wrap(Kind::Emphasis, self, &e.content)?,
            Inline::Strong(e) => wrap(Kind::Strong, self, &e.content)?,
            Inline::Strikeout(e) => wrap(Kind::Strikethrough, self, &e.content)?,
            Inline::Link(l) => wrap(
                Kind::Link {
                    url: l.target.0.clone(),
                },
                self,
                &l.content,
            )?,
            Inline::Image(i) => Node::new(
                Kind::Image {
                    url: i.target.0.clone(),
                    alt: Node {
                        children: self.inlines(&i.content)?,
                        ..Node::new(Kind::Other, 0..0)
                    }
                    .plain_text(),
                },
                at,
            ),
            Inline::Code(c) => Node::new(Kind::Code(c.text.clone()), at),
            Inline::LineBreak(_) => Node::new(Kind::Break, at),
            _ => Node::new(Kind::Raw, at),
        };
        out.children.push(node);
        Some(())
    }

    /// A container drawn as its source: the bytes between its children are text.
    fn transparent(&mut self, content: &Inlines, at: Range<usize>, out: &mut Node) -> Option<()> {
        let mut pos = at.start;
        for child in content {
            let r = range(child.source_info())?;
            if r.start > pos {
                push_text(out, &self.text[pos..r.start], pos..r.start);
            }
            self.inline(child, out)?;
            pos = pos.max(r.end);
        }
        if at.end > pos {
            push_text(out, &self.text[pos..at.end], pos..at.end);
        }
        Some(())
    }
}

/// How a span of `class` draws, if the class says; `Raw` keeps its source.
fn span_kind(class: &str) -> Option<Kind> {
    match class {
        "mark" | "quarto-highlight" => Some(Kind::Highlight),
        "quarto-insert" => Some(Kind::Underline),
        "quarto-delete" => Some(Kind::Strikethrough),
        "quarto-edit-comment" | "quarto-note-reference" => Some(Kind::Raw),
        _ => None,
    }
}

/// Whether a task item's first string is a box, and whether it is checked.
fn task(blocks: &[Block]) -> Option<bool> {
    let (Block::Plain(pampa::pandoc::Plain { content, .. })
    | Block::Paragraph(pampa::pandoc::Paragraph { content, .. })) = blocks.first()?
    else {
        return None;
    };
    match content.first()? {
        Inline::Str(s) if s.text == "\u{2610}" => Some(false),
        Inline::Str(s) if s.text == "\u{2612}" => Some(true),
        _ => None,
    }
}

/// Drop a task's box and the space after it from its first paragraph.
fn strip_box(first: &mut Node) {
    let Some(Node {
        kind: Kind::Text(value),
        range,
        ..
    }) = first.children.first_mut()
    else {
        return;
    };
    // The text starts with the box as written (`[x]`), then spaces.
    let Some(rest) = value.get(3..) else { return };
    let trimmed = rest.trim_start_matches([' ', '\t']);
    let cut = value.len() - trimmed.len();
    *value = trimmed.to_owned();
    range.start += cut;
    if value.is_empty() {
        first.children.remove(0);
    }
}

/// A fenced block's language is its info string's first word, and its value the lines
/// between its fences, as written; `pampa` drops the final newline and may read
/// `{python}` as a class.
fn code_block(source: &str, text: &str) -> Kind {
    let indent = source.len() - source.trim_start_matches(' ').len();
    let fenced = source[indent..].starts_with("```") || source[indent..].starts_with("~~~");
    if !fenced {
        let value = if text.is_empty() {
            String::new()
        } else {
            format!("{text}\n")
        };
        return Kind::CodeBlock { lang: None, value };
    }
    let mut lines = source.split_inclusive('\n');
    let open = lines.next().unwrap_or("");
    let fence = open.trim_start();
    let ch = fence.as_bytes()[0];
    let len = fence.bytes().take_while(|&b| b == ch).count();
    let info = fence[len..].split_whitespace().next().map(str::to_owned);
    let mut body: Vec<&str> = lines.collect();
    let closes = body.last().is_some_and(|l| {
        let l = l.trim();
        l.len() >= len && l.bytes().all(|b| b == ch)
    });
    if closes {
        body.pop();
    }
    let value = body
        .iter()
        .map(|l| {
            let spaces = l.len() - l.trim_start_matches(' ').len();
            &l[spaces.min(indent)..]
        })
        .collect::<String>();
    // The last line is written without its newline when the fence is unclosed at the end.
    let value = if !value.is_empty() && !value.ends_with('\n') {
        value + "\n"
    } else {
        value
    };
    Kind::CodeBlock { lang: info, value }
}

fn align(a: &Alignment) -> Align {
    match a {
        Alignment::Left => Align::Left,
        Alignment::Center => Align::Center,
        Alignment::Right => Align::Right,
        Alignment::Default => Align::None,
    }
}

/// Whether `a`'s bytes appear in `b` in order.
fn subsequence(a: &str, b: &str) -> bool {
    let mut b = b.bytes();
    a.bytes().all(|x| b.any(|y| y == x))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::md::parse_qmd;

    fn kinds(p: &Parsed) -> Vec<String> {
        p.nodes
            .iter()
            .map(|n| format!("{:?} {:?}", n.kind, n.range))
            .collect()
    }

    fn issues(p: &Parsed) -> Vec<(Range<usize>, bool)> {
        p.issues
            .iter()
            .map(|i| (i.range.clone(), i.error))
            .collect()
    }

    #[test]
    fn a_closed_div_is_one_block_and_an_open_one_is_not() {
        let text = "::: {.callout-note title=\"T\" collapse=true}\nHi\n\nThere\n:::\n\nAfter\n";
        let p = parse_qmd(text);
        let [div, after] = &p.nodes[..] else {
            panic!("{:?}", kinds(&p))
        };
        assert_eq!(
            div.kind,
            Kind::Div {
                classes: vec!["callout-note".into()],
                attrs: vec![
                    ("title".into(), "T".into()),
                    ("collapse".into(), "true".into())
                ],
            }
        );
        assert_eq!(div.range, 0..text.find("\n\nAfter").unwrap());
        assert_eq!(div.children.len(), 2);
        assert_eq!(after.range, text.find("After").unwrap()..text.len() - 1);
        // Being typed: no closing fence yet, so each block is read alone.
        let open = parse_qmd("::: {.callout-note}\nHi\n\nThere\n");
        assert_eq!(open.nodes.len(), 2);
        assert_eq!(kinds(&open)[1], "Paragraph 24..29");
    }

    #[test]
    fn an_error_stays_in_its_block() {
        let text = "A **bold\n\n# Next\n\n- a\n- b\n";
        let p = parse_qmd(text);
        assert_eq!(
            kinds(&p),
            [
                "Paragraph 0..8",
                "Heading(1) 10..16",
                "List { start: None } 18..25",
            ]
        );
        assert_eq!(issues(&p), [(0..8, true)]);
        assert_eq!(
            p.issues[0].message,
            "q2 cannot read this block: Unclosed Strong Star Emphasis (Q-2-13)"
        );
    }

    #[test]
    fn q2_readings_where_commonmark_differs() {
        // A setext underline is not a heading; CommonMark's heading is marked.
        for text in ["Title\n=====\n", "Title\n-----\n", "> Title\n> =====\n"] {
            let p = parse_qmd(text);
            assert!(
                !p.nodes.iter().any(|n| matches!(n.kind, Kind::Heading(_))),
                "{text:?}"
            );
            assert_eq!(p.issues.len(), 1, "{text:?}");
            assert!(p.issues[0].message.contains("# headings"));
        }
        assert!(parse_qmd("# Title\n").issues.is_empty());
        // So is a reference link, in each form, and its definition, here in a quote;
        // not an inline link or autolink.
        let text =
            "[a][r], [r][], [r], ![i][r], [c](u) <https://x.org>\n\n> [r]: https://r.org \"T\"\n";
        let p = parse_qmd(text);
        let marked: Vec<_> = p.issues.iter().map(|i| &text[i.range.clone()]).collect();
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
        assert!(p.issues[4].message.contains("link definitions"));
        // Definition lists are not read: a warning where the definition is.
        let p = parse_qmd("Term\n: definition\n");
        assert_eq!(kinds(&p), ["Paragraph 0..4", "Paragraph 5..17"]);
        assert_eq!(issues(&p), [(5..17, false)]);
        assert_eq!(
            p.issues[0].message,
            "Pandoc definition lists are not supported (Q-2-54)"
        );
        // Indented code is an error; CommonMark's reading is shown.
        let p = parse_qmd("    code\n");
        assert!(matches!(p.nodes[0].kind, Kind::CodeBlock { .. }));
        assert_eq!(issues(&p), [(0..8, true)]);
        // So is a second word in a fence's info string.
        let p = parse_qmd("```rust title\nfn f() {}\n```\n");
        let Kind::CodeBlock { lang, value } = &p.nodes[0].kind else {
            panic!("{:?}", kinds(&p))
        };
        assert_eq!(
            (lang.as_deref(), value.as_str()),
            (Some("rust"), "fn f() {}\n")
        );
        assert_eq!(issues(&p), [(0..27, true)]);
    }

    #[test]
    fn repaired_and_intended_constructs_are_not_marked() {
        // Export escapes a lone quote; raw HTML is passed through.
        for text in [
            "A 5\" panel\n",
            "| a |\n|---|\n| 5\" b |\n",
            "A <b>tag</b> here\n",
        ] {
            assert!(parse_qmd(text).issues.is_empty(), "{text:?}");
        }
    }

    #[test]
    fn cells_tasks_and_inlines_map_to_their_source() {
        let text = "```{python}\n#| echo: false\nx = 1\n```\n\n- [x] done *now*\n- b\n";
        let p = parse_qmd(text);
        let Kind::CodeBlock { lang, value } = &p.nodes[0].kind else {
            panic!("{:?}", kinds(&p))
        };
        assert_eq!(lang.as_deref(), Some("{python}"));
        assert_eq!(value, "#| echo: false\nx = 1\n");
        let item = &p.nodes[1].children[0];
        assert_eq!(
            item.kind,
            Kind::Item {
                checked: Some(true),
                spread: false
            }
        );
        let para = &item.children[0];
        let words: Vec<_> = para
            .children
            .iter()
            .map(|n| &text[n.range.clone()])
            .collect();
        assert_eq!(words, ["done ", "*now*"]);
    }

    #[test]
    fn q2_inline_syntax_reads_as_styled_text() {
        let text = "[u]{.underline} [m]{.mark} [s]{.smallcaps} [c]{.red} {{< meta t >}} @fig-a [--d] [>>c]\n";
        let p = parse_qmd(text);
        let shown: Vec<_> = p.nodes[0]
            .children
            .iter()
            .filter(|n| n.kind != Kind::Text(" ".into()))
            .map(|n| {
                (
                    format!("{:?}", n.kind),
                    n.plain_text(),
                    &text[n.range.clone()],
                )
            })
            .collect();
        let expected = [
            ("Underline", "u", "[u]{.underline}"),
            ("Highlight", "m", "[m]{.mark}"),
            ("Span", "s", "[s]{.smallcaps}"),
            ("Span", "c", "[c]{.red}"),
            (
                "Code(\"{{< meta t >}}\")",
                "{{< meta t >}}",
                "{{< meta t >}}",
            ),
            ("Link { url: \"#fig-a\" }", "@fig-a", "@fig-a"),
            ("Strikethrough", "d", "[--d]"),
            ("Raw", "", "[>>c]"),
        ];
        let expected: Vec<_> = expected
            .iter()
            .map(|(k, t, s)| (k.to_string(), t.to_string(), *s))
            .collect();
        assert_eq!(shown, expected);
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
        let p = parse_qmd(text);
        let fixes: Vec<_> = p
            .issues
            .iter()
            .map(|i| {
                i.fix
                    .as_ref()
                    .map(|f| (&text[f.range.clone()], f.text.as_str()))
            })
            .collect();
        assert_eq!(
            fixes,
            [
                Some(("Title\n=====", "# Title")),
                Some(("Two\nlines\n---", "## Two lines")),
                // In a quote, the rewrite would drop the `>`.
                None,
                Some(("[a][r]", "[a](https://r.org \"A \\\"T\\\"\")")),
                Some(("[r][]", "[r](https://r.org \"A \\\"T\\\"\")")),
                Some(("![i][R]", "![i](https://r.org \"A \\\"T\\\"\")")),
                Some(("[x][s]", "[x](<a b.png>)")),
                // Links use both definitions still.
                None,
                None,
                Some(("Term\n: one", "- **Term**: one")),
                Some(("Many\n: a\n: b\n  more", "- **Many**\n  - a\n  - b more")),
                Some(("Many\n: a\n: b\n  more", "- **Many**\n  - a\n  - b more")),
                Some(("    let x = 1;\n    x", "```\nlet x = 1;\nx\n```")),
                Some((
                    "```python title=\"a b.py\" numbered",
                    "```{.python .numbered title=\"a b.py\"}"
                )),
            ]
        );
        // Applied together, then the unused definitions deleted, nothing is left to mark
        // but the quoted heading.
        let fixed = crate::md::fix_all(text);
        let left: Vec<_> = parse_qmd(&fixed)
            .issues
            .iter()
            .map(|i| fixed[i.range.clone()].to_owned())
            .collect();
        assert_eq!(left, ["Quoted\n> ==="], "{fixed}");
        assert!(
            !fixed.contains("[r]:") && !fixed.contains("[s]:"),
            "{fixed}"
        );
        assert!(fixed.contains("[x](<a b.png>).\n\n- **Term**"), "{fixed}");
    }

    #[test]
    fn every_prefix_reads_with_valid_ranges() {
        let text = "---\ntitle: T\n---\n\n# Head *one*\n\nA \"quote\" and **bold** [[Note|alias]].\n\n\
                    ::: {.callout-tip}\n## Tip\n\n- [ ] task\n- b\n  1. c\n:::\n\n\
                    | a | b |\n|---|--:|\n| `c` | d |\n\n```{r}\n#| echo: false\nplot()\n```\n\n\
                    > quote ![img](a.png)\n";
        fn check(text: &str, nodes: &[Node], within: Range<usize>) {
            let mut at = within.start;
            for n in nodes {
                let r = &n.range;
                assert!(
                    at <= r.start && r.start <= r.end && r.end <= within.end,
                    "{r:?} in {within:?}: {text:?}"
                );
                assert!(text.is_char_boundary(r.start) && text.is_char_boundary(r.end));
                check(text, &n.children, r.clone());
                at = if n.kind.is_inline() { r.end } else { r.start };
            }
        }
        for end in (0..=text.len()).filter(|&i| text.is_char_boundary(i)) {
            let prefix = &text[..end];
            let p = parse_qmd(prefix);
            check(prefix, &p.nodes, 0..prefix.len());
            for i in &p.issues {
                assert!(i.range.end <= prefix.len(), "{i:?}: {prefix:?}");
            }
        }
    }
}
