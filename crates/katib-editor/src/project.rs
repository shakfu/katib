//! Source text to the `BlockNode` tree gpui-kit renders, with leaf-to-source maps.
//!
//! The source is cut into segments of whole lines, one per top-level block or
//! blank line. The segment holding the caret is emitted as raw lines, so its
//! markdown syntax is visible and leaf bytes equal source bytes. Other segments
//! are formatted; their leaves map back to the source piecewise.
//!
//! A Quarto code cell off the caret draws by its options (`katib_core::compute`):
//! `include: false` hides it, `echo: false` hides its code once it has outputs,
//! and `output: false` hides its outputs. Output leaves map to no source byte;
//! the caret reaching one goes to the cell's start.

use std::{collections::HashMap, ops::Range};

use gpui_kit::base::text::editor_host::{
    BlockNode, CodeBlock, ColumnAlign, ImageNode, InlineNode, LinkMark, Paragraph, Table, TextMark,
};
use gpui_kit::{SharedString, hsla};
use katib_core::LinkKind;
use katib_core::compute::{self, Cell, Output, Record};
use katib_core::md::{self, Align, Kind, Node};

/// Quarto's callout types: a fenced div of class `callout-<type>` draws as a box.
pub const CALLOUTS: [&str; 5] = ["note", "tip", "warning", "important", "caution"];

/// The surface an HTML comment block draws in.
pub const COMMENT: &str = "comment";

/// The byte ranges of `text`'s workflow placeholders: `<% name %>`, a name of letters,
/// digits, `_` or `-`.
fn placeholders(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(open) = text[from..].find("<%").map(|i| from + i) {
        let Some(close) = text[open + 2..].find("%>").map(|i| open + 2 + i) else {
            break;
        };
        let name = text[open + 2..close].trim();
        let ok = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-');
        if ok {
            out.push(open..close + 2);
            from = close + 2;
        } else {
            from = open + 2;
        }
    }
    out
}

/// The surface a workflow template's or run's front matter summary draws in.
pub const WORKFLOW: &str = "workflow-summary";

/// The class, and surface, of a div Quarto leaves out of every render.
pub const HIDDEN: &str = "content-hidden";

/// Whether the segment at `source` is one HTML comment block.
fn is_comment(text: &str, source: &Range<usize>, nodes: &[&Node]) -> bool {
    let body = text[source.clone()].trim();
    matches!(
        nodes,
        [Node {
            kind: Kind::Other,
            ..
        }]
    ) && body.starts_with("<!--")
        && body.ends_with("-->")
}

/// Where one keyed leaf's bytes come from in the source.
#[derive(Clone, Debug, PartialEq)]
pub struct LeafMap {
    pub key: u64,
    /// `(leaf bytes, source bytes)` runs where the two are the same text, in order.
    pub pieces: Vec<(Range<usize>, Range<usize>)>,
    /// The source bytes this leaf stands for, markup included.
    pub source: Range<usize>,
}

impl LeafMap {
    /// The source offset for a leaf offset. Between runs (hidden markup), the next run's start.
    pub fn to_source(&self, leaf: usize) -> usize {
        for (l, s) in &self.pieces {
            // `leaf == l.end` is left to the next run, which starts there too.
            if leaf < l.end || leaf <= l.start {
                return s.start + leaf.saturating_sub(l.start);
            }
        }
        self.pieces.last().map_or(self.source.start, |(_, s)| s.end)
    }

    /// The leaf offset for a source offset, if the leaf shows that byte.
    pub fn to_leaf(&self, source: usize) -> Option<usize> {
        self.pieces
            .iter()
            .find(|(_, s)| s.start <= source && source <= s.end)
            .map(|(l, s)| l.start + (source - s.start))
    }

    /// The leaf bytes showing any part of `source`, for painting a selection.
    pub fn leaf_ranges(&self, source: &Range<usize>) -> Vec<Range<usize>> {
        self.pieces
            .iter()
            .filter_map(|(l, s)| {
                let start = source.start.max(s.start);
                let end = source.end.min(s.end);
                (start < end).then(|| l.start + (start - s.start)..l.start + (end - s.start))
            })
            .collect()
    }
}

#[derive(Debug)]
pub struct Segment {
    /// Whole lines, without the final newline.
    pub source: Range<usize>,
    pub blocks: Vec<BlockNode>,
    pub raw: bool,
}

#[derive(Debug, Default)]
pub struct Projection {
    pub segments: Vec<Segment>,
    /// Every leaf, in document order.
    pub leaves: Vec<LeafMap>,
    /// The keys of leaves drawing a code cell's outputs; they show no source.
    pub outputs: Vec<u64>,
    /// How many code blocks `reproject` carried over from the previous projection.
    pub reused: usize,
    /// What q2 rejects or warns about, outside the caret's segment.
    pub issues: Vec<md::Issue>,
}

/// Code blocks by language and code.
type CodeBlocks<'a> = HashMap<(Option<SharedString>, SharedString), &'a CodeBlock>;

impl Projection {
    pub fn leaf(&self, key: u64) -> Option<&LeafMap> {
        self.leaves.iter().find(|l| l.key == key)
    }

    /// Whether carets `a` and `b` lie in the same segments, so `project` gives the same result
    /// for both on this projection's text.
    pub fn same_raw(&self, a: Option<usize>, b: Option<usize>) -> bool {
        a == b
            || self
                .segments
                .iter()
                .all(|s| holds(&s.source, a) == holds(&s.source, b))
    }
}

/// Whether caret `head` lies in `source`, which then shows as raw lines.
fn holds(source: &Range<usize>, head: Option<usize>) -> bool {
    head.is_some_and(|h| source.start <= h && h <= source.end)
}

/// Project `text` with the caret at byte `head`; `None` (the editor is not
/// focused) draws every block formatted.
pub fn project(text: &str, head: Option<usize>) -> Projection {
    project_with(text, head, None)
}

/// `project`, drawing code cells with their outputs from `record`.
pub fn project_with(text: &str, head: Option<usize>, record: Option<&Record>) -> Projection {
    reproject(text, head, record, &Projection::default())
}

/// `project_with`, reusing each code block of `prev` whose language and code
/// are unchanged. A reused block keeps its syntax highlights; a new one is
/// highlighted again on its first render.
pub fn reproject(
    text: &str,
    head: Option<usize>,
    record: Option<&Record>,
    prev: &Projection,
) -> Projection {
    let reuse: CodeBlocks = prev
        .segments
        .iter()
        .flat_map(|s| &s.blocks)
        .filter_map(|b| match b {
            BlockNode::CodeBlock(c) => Some(((c.lang(), c.code()), c)),
            _ => None,
        })
        .collect();
    let md::Parsed {
        nodes: root,
        mut issues,
    } = md::parse_qmd(text);
    let cells = compute::cells(text, &root);
    let mut out = Projection::default();
    let mut keys = 0u64;
    for (source, nodes) in segments(text, &root) {
        let active = holds(&source, head);
        if active {
            issues.retain(|i| i.range.end < source.start || source.end < i.range.start);
        }
        let first_leaf = out.leaves.len();
        let front_matter = matches!(
            nodes.as_slice(),
            [Node {
                kind: Kind::FrontMatter,
                ..
            }]
        );
        let formatted = if active || nodes.is_empty() {
            None
        } else if front_matter {
            // Hidden until the caret enters it; Up on the first line reaches offset 0. A
            // workflow template's or run's shows a summary, which stands for it as a cell's
            // output does for its cell.
            match katib_core::workflow::summary(text) {
                None => Some(Vec::new()),
                Some(summary) => {
                    let mut cx = Cx {
                        text,
                        keys: &mut keys,
                        leaves: &mut out.leaves,
                        outputs: &mut out.outputs,
                        reuse: &reuse,
                        reused: &mut out.reused,
                    };
                    let children = cx.outputs(&[Output::Markdown(summary)], &source);
                    Some(vec![BlockNode::Surface {
                        name: WORKFLOW.into(),
                        children,
                        span: None,
                    }])
                }
            }
        } else {
            let mut cx = Cx {
                text,
                keys: &mut keys,
                leaves: &mut out.leaves,
                outputs: &mut out.outputs,
                reuse: &reuse,
                reused: &mut out.reused,
            };
            nodes
                .iter()
                .map(
                    |n| match cells.iter().find(|c| c.range.start == n.range.start) {
                        Some(cell) => cx.cell(n, cell, record),
                        None => cx.block(n).map(|b| vec![b]),
                    },
                )
                .collect::<Option<Vec<_>>>()
                .map(|blocks| blocks.concat())
        };
        let (blocks, raw) = match formatted {
            Some(blocks) => (blocks, false),
            None => {
                out.leaves.truncate(first_leaf);
                // Blank lines are drawn as empty lines, so vertical space follows
                // the source and every line has somewhere to put the caret.
                let (heading, info) = match nodes.as_slice() {
                    [
                        Node {
                            kind: Kind::Heading(level),
                            ..
                        },
                    ] => (Some(*level), None),
                    [
                        Node {
                            kind: Kind::CodeBlock { lang, .. },
                            ..
                        },
                    ] => (None, Some(lang.as_deref())),
                    _ => (None, None),
                };
                let code = info.and_then(|info| {
                    raw_code(text, source.clone(), info, &mut keys, &mut out.leaves)
                });
                let mut blocks = code.unwrap_or_else(|| {
                    raw_lines(text, source.clone(), heading, &mut keys, &mut out.leaves)
                });
                // An HTML comment is notes for the writer or an agent, not the document: its
                // source stays, drawn muted.
                if is_comment(text, &source, &nodes) {
                    blocks = vec![BlockNode::Surface {
                        name: COMMENT.into(),
                        children: blocks,
                        span: None,
                    }];
                }
                (blocks, true)
            }
        };
        out.segments.push(Segment {
            source,
            blocks,
            raw,
        });
    }
    out.issues = issues;
    out
}

/// A div's `title` attribute as a paragraph mapped to the value in its opening line.
fn title_node(text: &str, div: Range<usize>, title: &str) -> Option<Node> {
    let line = &text[div.start
        ..text[div.start..]
            .find('\n')
            .map_or(text.len(), |i| div.start + i)];
    let at = line.find("title=")? + "title=".len();
    let quoted = line[at..].starts_with(['"', '\'']);
    let start = at + usize::from(quoted);
    let len = match quoted {
        true => line[start..].find(&line[at..at + 1])?,
        false => line[start..].find([' ', '}']).unwrap_or(line.len() - start),
    };
    let range = div.start + start..div.start + start + len;
    Some(Node {
        kind: Kind::Paragraph,
        range: range.clone(),
        children: vec![Node {
            kind: Kind::Text(title.to_owned()),
            range,
            children: Vec::new(),
        }],
    })
}

/// The callout class among a div's `classes`, if it has one.
fn callout(classes: &[String]) -> Option<&str> {
    classes.iter().map(String::as_str).find(|c| {
        c.strip_prefix("callout-")
            .is_some_and(|k| CALLOUTS.contains(&k))
    })
}

/// Cut `text` into line-aligned segments: one per run of top-level nodes that
/// share lines, and one per line no node covers.
fn segments<'a>(text: &str, nodes: &'a [Node]) -> Vec<(Range<usize>, Vec<&'a Node>)> {
    let line_start = |o: usize| text[..o].rfind('\n').map_or(0, |i| i + 1);
    let line_end = |o: usize| text[o..].find('\n').map_or(text.len(), |i| o + i);
    let mut out: Vec<(Range<usize>, Vec<&Node>)> = Vec::new();
    let mut cursor = 0;
    let push_blank = |out: &mut Vec<_>, from: usize, to: usize| {
        let mut at = from;
        while at < to {
            let end = line_end(at);
            out.push((at..end, Vec::new()));
            at = end + 1;
        }
    };
    for node in nodes {
        let p = &node.range;
        let start = line_start(p.start);
        let end = line_end(
            p.end
                .max(p.start + 1)
                .min(text.len())
                .saturating_sub(1)
                .max(p.start),
        );
        if let Some(last) = out
            .last_mut()
            .filter(|(r, n)| !n.is_empty() && start <= r.end)
        {
            last.0.end = last.0.end.max(end);
            last.1.push(node);
        } else {
            push_blank(&mut out, cursor, start);
            out.push((start..end, vec![node]));
        }
        cursor = (end + 1).min(text.len() + 1);
    }
    push_blank(&mut out, cursor, text.len());
    // A trailing newline (or an empty text) leaves an empty last line for the caret.
    if cursor <= text.len()
        && (text.is_empty() || text.ends_with('\n'))
        && out.last().is_none_or(|(r, _)| r.end < text.len())
    {
        out.push((text.len()..text.len(), Vec::new()));
    }
    out
}

fn raw_lines(
    text: &str,
    source: Range<usize>,
    heading: Option<u8>,
    keys: &mut u64,
    leaves: &mut Vec<LeafMap>,
) -> Vec<BlockNode> {
    let mut blocks = Vec::new();
    let mut start = source.start;
    loop {
        let end = text[start..source.end]
            .find('\n')
            .map_or(source.end, |i| start + i);
        let line = &text[start..end];
        *keys += 1;
        let mut para = Paragraph::default();
        if !line.is_empty() {
            para.push(
                InlineNode::new(line.to_owned()).marks(vec![(0..line.len(), TextMark::default())]),
            );
        }
        let para = para.with_leaf_key(*keys);
        leaves.push(LeafMap {
            key: *keys,
            pieces: vec![(0..line.len(), start..end)],
            source: start..end,
        });
        blocks.push(match heading {
            Some(level) if start == source.start => BlockNode::Heading {
                level,
                children: para,
                span: None,
            },
            _ => BlockNode::Paragraph(para),
        });
        if end >= source.end {
            return blocks;
        }
        start = end + 1;
    }
}

/// A fenced code block's raw lines, its body drawn as one highlighted code leaf whose
/// bytes equal the source's. `None` for an indented or empty block, which stays plain
/// lines.
fn raw_code(
    text: &str,
    source: Range<usize>,
    info: Option<&str>,
    keys: &mut u64,
    leaves: &mut Vec<LeafMap>,
) -> Option<Vec<BlockNode>> {
    let slice = &text[source.clone()];
    let fence = |line: &str| line.starts_with("```") || line.starts_with("~~~");
    if !fence(slice) {
        return None;
    }
    let body_start = source.start + slice.find('\n')? + 1;
    // An unclosed fence runs to the end of the segment.
    let last = source.start + slice.rfind('\n').map_or(0, |i| i + 1);
    let (body_end, close) = if last >= body_start && fence(text[last..source.end].trim_start()) {
        (last.saturating_sub(1), Some(last..source.end))
    } else {
        (source.end, None)
    };
    if body_start >= body_end {
        return None;
    }
    let mut blocks = raw_lines(text, source.start..body_start - 1, None, keys, leaves);
    *keys += 1;
    leaves.push(LeafMap {
        key: *keys,
        pieces: vec![(0..body_end - body_start, body_start..body_end)],
        source: body_start..body_end,
    });
    let lang = info.and_then(compute::code_lang).map(str::to_owned);
    let code = CodeBlock::from_code(text[body_start..body_end].to_owned(), lang);
    blocks.push(BlockNode::CodeBlock(code.with_leaf_key(*keys)));
    if let Some(close) = close {
        blocks.extend(raw_lines(text, close, None, keys, leaves));
    }
    Some(blocks)
}

/// Runs where `value` and `source` hold the same bytes, matched greedily.
/// Source bytes the value lacks (escapes, indentation, fences) are skipped.
fn align(value: &str, source: &str) -> Vec<(Range<usize>, Range<usize>)> {
    let (v, s) = (value.as_bytes(), source.as_bytes());
    let (mut i, mut j) = (0, 0);
    let mut out: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    while i < v.len() && j < s.len() {
        if v[i] == s[j] || (v[i] == b' ' && s[j] == b'\n') {
            match out.last_mut() {
                Some((l, r)) if l.end == i && r.end == j => {
                    l.end += 1;
                    r.end += 1;
                }
                _ => out.push((i..i + 1, j..j + 1)),
            }
            i += 1;
        }
        j += 1;
    }
    out
}

struct Cx<'a> {
    text: &'a str,
    keys: &'a mut u64,
    leaves: &'a mut Vec<LeafMap>,
    outputs: &'a mut Vec<u64>,
    reuse: &'a CodeBlocks<'a>,
    reused: &'a mut usize,
}

/// A paragraph under construction: its rendered text length and its runs.
struct Inline {
    para: Paragraph,
    len: usize,
    pieces: Vec<(Range<usize>, Range<usize>)>,
}

impl Cx<'_> {
    fn key(&mut self) -> u64 {
        *self.keys += 1;
        *self.keys
    }

    /// A block, or `None` when it has no formatted form here and the segment stays raw.
    fn block(&mut self, node: &Node) -> Option<BlockNode> {
        let blocks = |cx: &mut Self| {
            node.children
                .iter()
                .map(|c| cx.block(c))
                .collect::<Option<Vec<_>>>()
        };
        Some(match &node.kind {
            Kind::Paragraph => BlockNode::Paragraph(self.paragraph(node)),
            Kind::Heading(level) => BlockNode::Heading {
                level: *level,
                children: self.paragraph(node),
                span: None,
            },
            // A callout's own title, its `title` attribute or else its first heading,
            // replaces the type's name and draws as that name does. A minimal one has none.
            Kind::Div { classes, attrs } if let Some(class) = callout(classes) => {
                let attr = |k: &str| attrs.iter().find(|(key, _)| key == k).map(|(_, v)| v);
                let mut children = blocks(self)?;
                if attr("appearance").is_some_and(|a| a == "minimal") {
                    return Some(BlockNode::Surface {
                        name: format!("{class}-minimal").into(),
                        children,
                        span: None,
                    });
                }
                let title = match attr("title") {
                    Some(title) => {
                        title_node(self.text, node.range.clone(), title).map(|n| self.paragraph(&n))
                    }
                    None if matches!(children.first(), Some(BlockNode::Heading { .. })) => {
                        match children.remove(0) {
                            BlockNode::Heading { children, .. } => Some(children),
                            _ => None,
                        }
                    }
                    None => None,
                };
                let titled = title.is_some();
                if let Some(title) = title {
                    children.insert(
                        0,
                        BlockNode::Surface {
                            name: format!("{class}-title").into(),
                            children: vec![BlockNode::Paragraph(title)],
                            span: None,
                        },
                    );
                }
                BlockNode::Surface {
                    name: if titled {
                        format!("{class}-titled").into()
                    } else {
                        class.into()
                    },
                    children,
                    span: None,
                }
            }
            // Left out of every render, such as a workflow step's instruction: formatted, muted.
            Kind::Div { classes, .. } if classes.iter().any(|c| c == HIDDEN) => {
                BlockNode::Surface {
                    name: HIDDEN.into(),
                    children: blocks(self)?,
                    span: None,
                }
            }
            // Another fenced div: set off as a quote is.
            Kind::Blockquote | Kind::Div { .. } => BlockNode::Blockquote {
                children: blocks(self)?,
                span: None,
            },
            Kind::List { start } => BlockNode::List {
                children: blocks(self)?,
                ordered: start.is_some(),
                start: start.and_then(|n| u32::try_from(n).ok()),
                span: None,
            },
            Kind::Item { checked, spread } => BlockNode::ListItem {
                children: blocks(self)?,
                spread: *spread,
                checked: *checked,
                task_marker: None,
                span: None,
            },
            Kind::CodeBlock { lang, value } => {
                let src = node.range.clone();
                let slice = &self.text[src.clone()];
                // A fence line is not code; skip it so `align` cannot match the info string.
                let mut body = if slice.starts_with("```") || slice.starts_with("~~~") {
                    slice.find('\n').map_or(src.end, |i| src.start + i + 1)
                } else {
                    src.start
                };
                // A cell's `#|` option lines are not shown, as Quarto shows none.
                let info = lang.as_deref();
                let options = if info.and_then(compute::cell_lang).is_some() {
                    compute::options_len(value)
                } else {
                    0
                };
                let value = match value.get(..options) {
                    Some(lines) if self.text[body..].starts_with(lines) => {
                        body += options;
                        &value[options..]
                    }
                    _ => value.as_str(),
                };
                let key = self.key();
                let pieces = align(value, &self.text[body..src.end])
                    .into_iter()
                    .map(|(l, s)| (l, body + s.start..body + s.end))
                    .collect();
                self.leaves.push(LeafMap {
                    key,
                    pieces,
                    source: src,
                });
                let lang: Option<SharedString> = info
                    .and_then(compute::code_lang)
                    .map(|l| l.to_owned().into());
                let code = SharedString::from(value.to_owned());
                // A clone shares the highlight cache; rekeying gives it fresh state.
                let block = match self.reuse.get(&(lang.clone(), code.clone())) {
                    Some(old) => {
                        *self.reused += 1;
                        (*old).clone()
                    }
                    None => CodeBlock::from_code(code, lang),
                };
                BlockNode::CodeBlock(block.with_leaf_key(key))
            }
            Kind::Rule => BlockNode::HorizontalRule { span: None },
            Kind::Table { aligns } => {
                let rows = node
                    .children
                    .iter()
                    .map(|row| row.children.iter().map(|c| self.paragraph(c)).collect())
                    .collect();
                let aligns = aligns
                    .iter()
                    .map(|a| match a {
                        Align::None => ColumnAlign::None,
                        Align::Left => ColumnAlign::Left,
                        Align::Center => ColumnAlign::Center,
                        Align::Right => ColumnAlign::Right,
                    })
                    .collect();
                BlockNode::Table(Table::new(rows, aligns))
            }
            _ => return None,
        })
    }

    /// A code cell, drawn by its options with its outputs, if `record` has them.
    fn cell(
        &mut self,
        node: &Node,
        cell: &Cell,
        record: Option<&Record>,
    ) -> Option<Vec<BlockNode>> {
        let o = cell.options;
        if !o.include {
            return Some(Vec::new());
        }
        let shows_output = o.output && cell.executes();
        let outputs = record
            .filter(|_| shows_output)
            .and_then(|r| r.outputs(&cell.code, cell.occurrence));
        // Code hidden by `echo: false` shows until there is output in its place.
        let code = o.echo || (shows_output && outputs.is_none());
        let mut blocks = if code {
            vec![self.block(node)?]
        } else {
            Vec::new()
        };
        blocks.extend(self.outputs(outputs.unwrap_or_default(), &node.range));
        Some(blocks)
    }

    /// Blocks for a markdown output; one with no formatted form shows its source.
    fn markdown(&mut self, text: &str) -> Vec<BlockNode> {
        let mut cx = Cx {
            text,
            keys: &mut *self.keys,
            leaves: &mut *self.leaves,
            outputs: &mut *self.outputs,
            reuse: self.reuse,
            reused: &mut *self.reused,
        };
        md::parse(text)
            .iter()
            .map(|node| {
                cx.block(node)
                    .unwrap_or_else(|| cx.code(text[node.range.clone()].to_owned()))
            })
            .collect()
    }

    /// Blocks for a cell's outputs. Their leaves stand for the cell's `source`
    /// and show none of its bytes.
    fn outputs(&mut self, outputs: &[Output], source: &Range<usize>) -> Vec<BlockNode> {
        let first = self.leaves.len();
        let mut blocks = Vec::new();
        for output in outputs {
            match output {
                Output::Markdown(text) => blocks.extend(self.markdown(text)),
                Output::Image(path) => {
                    let key = self.key();
                    let mut inline = Inline {
                        para: Paragraph::default(),
                        len: 0,
                        pieces: Vec::new(),
                    };
                    push_image(&mut inline, path, "");
                    self.leaves.push(LeafMap {
                        key,
                        pieces: Vec::new(),
                        source: source.clone(),
                    });
                    blocks.push(BlockNode::Paragraph(inline.para.with_leaf_key(key)));
                }
                Output::Html {
                    live: Some(text), ..
                } => blocks.extend(self.markdown(text)),
                Output::Html { live: None, .. } => blocks.push(self.code(
                    "Interactive HTML output: exports show it; live mode cannot.".to_owned(),
                )),
                Output::Text(text) => blocks.push(self.code(text.trim_end().to_owned())),
                Output::Error(text) => blocks.push(self.code(format!("Error: {text}"))),
            }
        }
        for leaf in &mut self.leaves[first..] {
            leaf.pieces.clear();
            leaf.source = source.clone();
            self.outputs.push(leaf.key);
        }
        blocks
    }

    /// A code block of `text` with a leaf of its own; the caller maps the leaf.
    fn code(&mut self, text: String) -> BlockNode {
        let key = self.key();
        self.leaves.push(LeafMap {
            key,
            pieces: Vec::new(),
            source: 0..0,
        });
        BlockNode::CodeBlock(CodeBlock::from_code(text, None::<String>).with_leaf_key(key))
    }

    fn paragraph(&mut self, node: &Node) -> Paragraph {
        let key = self.key();
        let mut inline = Inline {
            para: Paragraph::default(),
            len: 0,
            pieces: Vec::new(),
        };
        for child in &node.children {
            self.inline(child, &TextMark::default(), &mut inline);
        }
        self.leaves.push(LeafMap {
            key,
            pieces: inline.pieces,
            source: node.range.clone(),
        });
        inline.para.with_leaf_key(key)
    }

    fn inline(&mut self, node: &Node, mark: &TextMark, out: &mut Inline) {
        let src = node.range.clone();
        let source = &self.text[src.clone()];
        match &node.kind {
            Kind::Text(value) => self.text_with_placeholders(value, src, mark, out),
            Kind::Strong => self.children(&node.children, &mark.clone().bold(), out),
            Kind::Emphasis => self.children(&node.children, &mark.clone().italic(), out),
            Kind::Strikethrough => {
                self.children(&node.children, &mark.clone().strikethrough(), out)
            }
            Kind::Underline => self.children(&node.children, &mark.clone().underline(), out),
            // Translucent green, which reads on light and dark themes; yellow would
            // match the amber of a warning mark.
            Kind::Highlight => {
                let mark = mark.clone().highlight(hsla(100. / 360., 0.7, 0.5, 0.3));
                self.children(&node.children, &mark, out)
            }
            Kind::Span => self.children(&node.children, mark, out),
            Kind::Link { url } => {
                let link = mark.clone().link(LinkMark {
                    url: url.clone().into(),
                    ..Default::default()
                });
                self.children(&node.children, &link, out);
            }
            Kind::Code(value) => push(out, value, source, src.start, &mark.clone().code()),
            // Local images are drawn; a remote one stays alt text, since fetching
            // it would tell its server whenever this note is read.
            Kind::Image { url, alt } if !has_scheme(url) => push_image(out, url, alt),
            Kind::Image { alt, .. } => push(out, alt, source, src.start, &mark.clone().italic()),
            Kind::Break => push(out, "\n", "\n", src.start, mark),
            _ => push(out, source, source, src.start, mark),
        }
    }

    fn children(&mut self, children: &[Node], mark: &TextMark, out: &mut Inline) {
        for child in children {
            self.inline(child, mark, out);
        }
    }

    /// A text node, with each workflow placeholder (`<% name %>`) set off. Text with escapes
    /// (`value` unlike its source) is not split, so leaves keep mapping to the source.
    fn text_with_placeholders(
        &mut self,
        value: &str,
        src: Range<usize>,
        mark: &TextMark,
        out: &mut Inline,
    ) {
        let slice = &self.text[src.clone()];
        let spans = placeholders(slice);
        if spans.is_empty() || value != slice {
            return self.text_with_links(value, src, mark, out);
        }
        // Translucent blue: apart from the green of a highlight and the amber of a warning.
        let set_off = mark.clone().highlight(hsla(210. / 360., 0.7, 0.5, 0.18));
        let mut at = 0;
        for span in spans {
            if at < span.start {
                let part = src.start + at..src.start + span.start;
                self.text_with_links(&slice[at..span.start], part, mark, out);
            }
            let text = &slice[span.clone()];
            push(out, text, text, src.start + span.start, &set_off);
            at = span.end;
        }
        if at < slice.len() {
            self.text_with_links(&slice[at..], src.start + at..src.end, mark, out);
        }
    }

    /// A text node, with each `[[target|label]]` drawn as its label and marked as
    /// a link, and each bare URL or email address marked as one.
    fn text_with_links(
        &mut self,
        value: &str,
        src: Range<usize>,
        mark: &TextMark,
        out: &mut Inline,
    ) {
        let slice = &self.text[src.clone()];
        let mut links = Vec::new();
        katib_core::text_links(slice, src.start, mark.link.is_none(), &mut links);
        if links.is_empty() {
            return push(out, value, slice, src.start, mark);
        }
        let mut at = src.start;
        for link in links {
            let before = &self.text[at..link.range.start];
            push(out, before, before, at, mark);
            let whole = &self.text[link.range.clone()];
            if link.kind == LinkKind::External {
                let link_mark = mark.clone().link(LinkMark {
                    url: link.target.clone().into(),
                    ..Default::default()
                });
                push(out, whole, whole, link.range.start, &link_mark);
                at = link.range.end;
                continue;
            }
            let shown = link
                .label
                .clone()
                .unwrap_or_else(|| whole[2..whole.len() - 2].trim().to_owned());
            let url = format!("wiki:{}", link.target);
            let link_mark = mark.clone().link(LinkMark {
                url: url.into(),
                ..Default::default()
            });
            // Map the label to where it is written: after the `|`, or the whole reference.
            let label_at = whole
                .rfind(shown.as_str())
                .map_or(link.range.start, |i| link.range.start + i);
            push(
                out,
                &shown,
                &self.text[label_at..link.range.end],
                label_at,
                &link_mark,
            );
            at = link.range.end;
        }
        let rest = &self.text[at..src.end];
        push(out, rest, rest, at, mark);
    }
}

/// Append an image. It is one atom (`U+FFFC`, 3 bytes) in the leaf, with no
/// source run, so the caret skips it as it skips hidden markup.
fn push_image(out: &mut Inline, url: &str, alt: &str) {
    let mut image = ImageNode::default();
    image.url = url.to_owned().into();
    image.alt = (!alt.is_empty()).then(|| alt.to_owned().into());
    out.para.push(InlineNode::image(image));
    out.len += '\u{fffc}'.len_utf8();
}

/// Whether `url` names a scheme (`https:`, `data:`), not a path.
fn has_scheme(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, _)| {
        scheme.len() > 1
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    })
}

/// Append `value`, drawn from `source` starting at byte `offset`.
fn push(out: &mut Inline, value: &str, source: &str, offset: usize, mark: &TextMark) {
    if value.is_empty() {
        return;
    }
    // A soft line break draws as a space; both are one byte, so offsets hold.
    let shown = if value == "\n" {
        value.to_owned()
    } else {
        value.replace('\n', " ")
    };
    for (l, s) in align(value, source) {
        out.pieces.push((
            out.len + l.start..out.len + l.end,
            offset + s.start..offset + s.end,
        ));
    }
    out.para
        .push(InlineNode::new(shown.clone()).marks(vec![(0..shown.len(), mark.clone())]));
    out.len += shown.len();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(p: &Projection) -> Vec<(String, bool, usize)> {
        p.segments
            .iter()
            .map(|s| (format!("{:?}", s.source), s.raw, s.blocks.len()))
            .collect()
    }

    #[test]
    fn carets_in_the_same_segments_project_the_same() {
        let text = "# T\n\npara **one**\npara two\n\n- a\n- [[b]]\n\n```\ncode\n```\n";
        let shown = |p: &Projection| format!("{:?} {:?}", p.segments, p.leaves);
        let heads: Vec<_> = [None]
            .into_iter()
            .chain((0..=text.len()).map(Some))
            .collect();
        let mut reused = 0;
        for &a in &heads {
            let from_a = project(text, a);
            for &b in &heads {
                if from_a.same_raw(a, b) {
                    assert_eq!(shown(&from_a), shown(&project(text, b)), "{a:?} {b:?}");
                    reused += 1;
                }
            }
        }
        // Most caret moves stay in their segment, so most frames reuse the projection.
        assert!(reused > heads.len() * 2, "{reused}");
        let p = project(text, Some(0));
        assert!(!p.same_raw(Some(0), Some(6)));
        assert!(!p.same_raw(Some(0), None));
    }

    #[test]
    fn segments_are_whole_lines() {
        let text = "# T\n\npara one\npara two\n\n- a\n- b\n";
        let p = project(text, Some(0));
        assert_eq!(
            kinds(&p),
            [
                ("0..3".into(), true, 1),    // heading, with the caret: raw
                ("4..4".into(), true, 1),    // blank line, drawn empty
                ("5..22".into(), false, 1),  // paragraph, formatted
                ("23..23".into(), true, 1),  // blank
                ("24..31".into(), false, 1), // list
                ("32..32".into(), true, 1),  // empty last line
            ]
        );
    }

    #[test]
    fn caret_on_a_blank_line_shows_it() {
        let p = project("a\n\nb", Some(2));
        assert_eq!(kinds(&p)[1], ("2..2".into(), true, 1));
        let p = project("", Some(0));
        assert_eq!(kinds(&p), [("0..0".into(), true, 1)]);
        let p = project("a\n", Some(2));
        assert_eq!(kinds(&p)[1], ("2..2".into(), true, 1));
    }

    #[test]
    fn raw_leaves_are_the_source() {
        let text = "x\n\n- a\n- b";
        let p = project(text, Some(5));
        let raw: Vec<_> = p.leaves.iter().map(|l| &text[l.source.clone()]).collect();
        assert_eq!(raw, ["x", "", "- a", "- b"]);
        let leaf = &p.leaves[3];
        assert_eq!(leaf.to_leaf(text.len()), Some(3));
        assert_eq!(leaf.to_source(1), 8);
    }

    #[test]
    fn formatted_leaf_maps_around_hidden_markup() {
        let text = "x\n\nsee **bold** and [[Page|label]] end";
        let p = project(text, Some(0));
        let leaf = p.leaves.last().unwrap();
        // Rendered: "see bold and label end"
        assert_eq!(leaf.to_source(4), text.find("bold").unwrap());
        assert_eq!(leaf.to_source(13), text.find("label").unwrap());
        assert_eq!(leaf.to_leaf(text.find("end").unwrap()), Some(19));
        assert_eq!(leaf.to_leaf(text.find("**").unwrap()), Some(4));
    }

    #[test]
    fn selection_maps_to_shown_bytes_only() {
        let text = "x\n\na *b* c";
        let p = project(text, Some(0));
        let leaf = p.leaves.last().unwrap();
        // Source "a *b* c" selected whole; rendered "a b c".
        assert_eq!(leaf.leaf_ranges(&(3..text.len())), [0..2, 2..3, 3..5]);
    }

    #[test]
    fn code_block_maps_its_body() {
        let text = "x\n\n```rust\nlet r = 1;\n```";
        let p = project(text, Some(0));
        let leaf = p.leaves.last().unwrap();
        assert_eq!(leaf.to_source(0), text.find("let").unwrap());
    }

    #[test]
    fn code_blocks_carry_a_highlighter_language() {
        let text = "x\n\n```{python}\nprint(1)\n```\n\n```{r echo=FALSE}\n1\n```\n\n```rust\nfn f() {}\n```\n\n```\nplain\n```\n\n```{.python}\n2\n```\n\n```{{python}}\n3\n```";
        let p = project(text, Some(0));
        let langs: Vec<_> = p
            .segments
            .iter()
            .flat_map(|s| &s.blocks)
            .filter_map(|b| match b {
                BlockNode::CodeBlock(c) => Some(c.lang().map(|l| l.to_string())),
                _ => None,
            })
            .collect();
        let want = [
            Some("python"),
            Some("r"),
            Some("rust"),
            None,
            Some("python"),
            Some("python"),
        ];
        assert_eq!(langs, want.map(|l| l.map(str::to_owned)));
    }

    #[test]
    fn reproject_reuses_unchanged_code_blocks() {
        let text =
            "x\n\n```{python}\nprint(1)\n```\n\n```rust\nfn f() {}\n```\n\n```rust\nfn g() {}\n```";
        let first = project(text, Some(0));
        assert_eq!(first.reused, 0);
        // A prose edit keeps all three.
        let prose = text.replacen('x', "xy", 1);
        assert_eq!(reproject(&prose, Some(0), None, &first).reused, 3);
        // New code, or the same code in another language, is not reused.
        let code = text.replace("fn g()", "fn h()");
        assert_eq!(reproject(&code, Some(0), None, &first).reused, 2);
        let lang = text.replace("{python}", "{r}");
        assert_eq!(reproject(&lang, Some(0), None, &first).reused, 2);
        let again = reproject(text, Some(0), None, &first);
        assert_eq!(blocks(&again), blocks(&first));
    }

    #[test]
    fn unsupported_blocks_stay_raw() {
        let text = "x\n\n```{=html}\n<div>\n```";
        let p = project(text, Some(0));
        assert!(p.segments.last().unwrap().raw);
        assert_eq!(p.segments.last().unwrap().blocks.len(), 3);
    }

    #[test]
    fn the_demo_workflow_template_draws_without_issues() {
        // Its placeholders and instruction divs must stay readable to q2.
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../demo/Workflows/research-summarize/README.md"
        );
        let text = std::fs::read_to_string(path).unwrap();
        let p = project(&text, None);
        assert!(p.issues.is_empty(), "{:?}", p.issues);
        let hidden = p
            .segments
            .iter()
            .filter(|s| matches!(s.blocks.as_slice(), [BlockNode::Surface { name, .. }] if name.as_ref() == HIDDEN))
            .count();
        assert_eq!(hidden, 4);
    }

    #[test]
    fn a_workflow_s_front_matter_draws_as_its_summary_and_leads_to_its_source() {
        let text = "---\nparams: {topic: ~}\nworkflow: {budget: 2}\n---\n\n## A\n\n\
                    ::: {.content-hidden}\nDo <% topic %>.\n:::\n";
        let p = project(text, Some(text.len()));
        let front = &p.segments[0];
        let [BlockNode::Surface { name, .. }] = front.blocks.as_slice() else {
            panic!("a summary: {:?}", front.blocks)
        };
        assert_eq!(name.as_ref(), WORKFLOW);
        // Its leaves show no source; each stands for the front matter.
        let summary: Vec<&LeafMap> = p
            .leaves
            .iter()
            .filter(|l| p.outputs.contains(&l.key))
            .collect();
        assert!(!summary.is_empty());
        assert!(
            summary
                .iter()
                .all(|l| l.source == front.source && l.pieces.is_empty())
        );
        // Another note's front matter stays hidden.
        let plain = project("---\ntitle: x\n---\n\nText\n", Some(22));
        assert!(plain.segments[0].blocks.is_empty());
    }

    #[test]
    fn placeholders_are_set_off_and_keep_their_source() {
        assert_eq!(
            placeholders("a <% x %> b <%y%> <% two words %> <% z"),
            [2..9, 12..17]
        );
        let text = "x\n\nPlan <% topic %> with [[a|b]].\n";
        let p = project(text, Some(0));
        // The placeholder's bytes still map back to the source.
        let at = text.find("<%").unwrap();
        let para = p.leaves.iter().find(|l| l.source.contains(&at)).unwrap();
        assert_eq!(para.to_source(para.to_leaf(at).unwrap()), at);
        let segment = p.segments.iter().find(|s| s.source.contains(&at)).unwrap();
        let drawn = format!("{:?}", segment.blocks);
        assert!(drawn.contains("highlight: Some"), "{drawn}");
    }

    #[test]
    fn a_hidden_div_is_formatted_in_its_own_surface() {
        let text = "x\n\n::: {.content-hidden}\nPlan **it**.\n:::\n";
        let p = project(text, Some(0));
        let div = p
            .segments
            .iter()
            .find(|s| text[s.source.clone()].starts_with(":::"))
            .unwrap();
        assert!(!div.raw);
        let [BlockNode::Surface { name, .. }] = div.blocks.as_slice() else {
            panic!("a surface: {:?}", div.blocks)
        };
        assert_eq!(name.as_ref(), HIDDEN);
    }

    #[test]
    fn a_comment_stays_source_in_a_muted_surface() {
        let text = "x\n\n<!-- Plan [[a|b]].\nTwo lines. -->\n\n<div>";
        let p = project(text, Some(0));
        let comment = &p.segments[2];
        assert!(comment.raw);
        let [BlockNode::Surface { name, children, .. }] = comment.blocks.as_slice() else {
            panic!("a surface: {:?}", comment.blocks)
        };
        assert_eq!(name.as_ref(), COMMENT);
        assert_eq!(children.len(), 2);
        // Its leaves are still the source, line by line.
        let lines: Vec<_> = p.leaves.iter().map(|l| &text[l.source.clone()]).collect();
        assert!(lines.contains(&"<!-- Plan [[a|b]]."), "{lines:?}");
        // Other raw HTML is not a comment.
        let div = p.segments.last().unwrap();
        assert!(!matches!(
            div.blocks.as_slice(),
            [BlockNode::Surface { .. }]
        ));
    }

    #[test]
    fn html_tag_lines_stay_raw_and_the_text_between_is_formatted() {
        // q2 reads a tag on its own line as a raw block, and the text between as a paragraph.
        let text = "x\n\n<div>\nhi\n</div>";
        let p = project(text, Some(0));
        let raw: Vec<_> = p.segments[2..].iter().map(|s| s.raw).collect();
        assert_eq!(raw, [true, false, true]);
        assert!(p.issues.is_empty());
    }

    #[test]
    fn a_table_is_formatted_with_one_leaf_per_cell() {
        let text = "x\n\n| a | **b** |\n|---|--:|\n| [[Page\\|c]] | d |";
        let p = project(text, Some(0));
        let table = p.segments.last().unwrap();
        assert!(!table.raw);
        let BlockNode::Table(t) = &table.blocks[0] else {
            panic!("a table")
        };
        assert_eq!(t.column_aligns(), [ColumnAlign::None, ColumnAlign::Right]);
        assert_eq!(t.rows().map(|r| r.count()).collect::<Vec<_>>(), [2, 2]);
        // Cells map back past hidden markup: "b" and the label "c".
        let cells = &p.leaves[p.leaves.len() - 4..];
        assert_eq!(cells[1].to_source(0), text.find("b**").unwrap());
        assert_eq!(cells[2].to_source(0), text.find("c]]").unwrap());
        // With the caret in it, the table shows its pipes.
        let raw = project(text, Some(text.find('d').unwrap()));
        assert!(raw.segments.last().unwrap().raw);
    }

    #[test]
    fn front_matter_hides_until_the_caret_enters_it() {
        let text = "---\ntitle: T\n---\n\nbody";
        let p = project(text, Some(text.len()));
        let first = &p.segments[0];
        assert_eq!(
            (first.source.clone(), first.raw, first.blocks.len()),
            (0..16, false, 0)
        );
        assert!(p.leaves.iter().all(|l| l.source.start > 16));
        assert!(project(text, Some(0)).segments[0].raw);
        assert!(project(text, None).segments[0].blocks.is_empty());
    }

    #[test]
    fn keys_are_unique() {
        let text = "# a\n\n- b\n  - c\n\n> d\n\ne";
        let p = project(text, Some(0));
        let mut keys: Vec<_> = p.leaves.iter().map(|l| l.key).collect();
        keys.dedup();
        assert_eq!(keys.len(), p.leaves.len());
    }

    #[test]
    fn reference_definitions_stay_visible() {
        // pulldown-cmark emits no event for a definition; its line must not read as blank.
        let text = "x\n\n[a]: https://a.org\n";
        let p = project(text, Some(0));
        assert_eq!(kinds(&p)[2], ("3..21".into(), true, 1));
    }

    #[test]
    fn link_in_a_tight_list_maps_its_label() {
        let text = "x\n\n- [demo](https://python.org) end";
        let p = project(text, Some(0));
        let leaf = p.leaves.last().unwrap();
        // Rendered: "demo end"
        assert_eq!(leaf.to_source(0), text.find("demo").unwrap());
        assert_eq!(leaf.to_leaf(text.find("end").unwrap()), Some(5));
    }

    #[test]
    fn bare_url_is_marked_as_a_link() {
        let text = "x\n\nsee www.a.org now";
        let p = project(text, Some(0));
        let leaf = p.leaves.last().unwrap();
        assert_eq!(leaf.to_leaf(text.find("now").unwrap()), Some(14));
        let BlockNode::Paragraph(para) = &p.segments.last().unwrap().blocks[0] else {
            panic!("a paragraph")
        };
        assert!(format!("{para:?}").contains("http://www.a.org"));
    }

    #[test]
    fn bare_email_is_marked_as_a_link() {
        let text = "x\n\nask a@b.org now";
        let p = project(text, Some(0));
        let BlockNode::Paragraph(para) = &p.segments.last().unwrap().blocks[0] else {
            panic!("a paragraph")
        };
        assert!(format!("{para:?}").contains("mailto:a@b.org"));
    }

    #[test]
    fn each_blank_line_is_its_own_empty_line() {
        // Return on a blank line must add a line the caret can be seen on.
        let p = project("a\n\n\n\n", Some(4));
        let lines: Vec<_> = kinds(&p).into_iter().skip(1).collect();
        assert_eq!(
            lines,
            [
                ("2..2".into(), true, 1),
                ("3..3".into(), true, 1),
                ("4..4".into(), true, 1),
                ("5..5".into(), true, 1),
            ]
        );
    }

    #[test]
    fn without_a_caret_every_block_is_formatted() {
        let text = "# Title\n\nbody **bold**\n";
        let p = project(text, None);
        let shown: Vec<_> = p
            .segments
            .iter()
            .filter(|s| !s.source.is_empty())
            .map(|s| s.raw)
            .collect();
        assert_eq!(shown, [false, false]);
        // With the caret in the heading, the heading shows its markdown.
        assert!(project(text, Some(0)).segments[0].raw);
    }

    /// A record from a response holding `cells` as (code, outputs).
    fn record(cells: &[(&str, &[Output])]) -> Record {
        // Markdown and text outputs write no file; the vault only satisfies the signature.
        // A directory per call: tests run in parallel, and each removes its own.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("katib-test-project-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let vault = katib_core::Vault::open(&dir).unwrap();
        let cells: Vec<_> = cells
            .iter()
            .map(|(code, outputs)| {
                let outputs: Vec<_> = outputs
                    .iter()
                    .map(|o| match o {
                        Output::Markdown(m) => serde_json::json!({"output_type": "execute_result", "data": {"text/markdown": m}}),
                        Output::Text(s) => serde_json::json!({"output_type": "stream", "text": s}),
                        Output::Html { html, .. } => serde_json::json!({"output_type": "display_data", "data": {"text/html": html}}),
                        _ => unreachable!(),
                    })
                    .collect();
                serde_json::json!({"cell_type": "code", "source": code, "outputs": outputs})
            })
            .collect();
        let ipynb = serde_json::json!({"cells": cells}).to_string();
        let record = katib_core::compute::read_record(&vault, &ipynb).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        record
    }

    const BOARD: &str = "x\n\n```{python}\n#| include: false\nfrom acme import company\n```\n\n```{python}\n#| echo: false\ncompany.pl(year=2026)\n```\n\n```{python}\nprint(1)\n```\n";
    const PL: &str = "#| echo: false\ncompany.pl(year=2026)\n";

    /// The blocks drawn, without blank lines.
    fn blocks(p: &Projection) -> Vec<String> {
        p.segments
            .iter()
            .filter(|s| !s.source.is_empty())
            .flat_map(|s| &s.blocks)
            .map(|b| match b {
                BlockNode::Paragraph(_) => "paragraph".into(),
                BlockNode::Table(_) => "table".into(),
                BlockNode::CodeBlock(c) => format!("code {:?}", c.code().trim_end()),
                other => format!("{other:?}").chars().take(12).collect(),
            })
            .collect()
    }

    #[test]
    fn code_cells_draw_by_options_with_their_outputs() {
        let table = Output::Markdown("| a |\n|---|\n| 1 |".into());
        let r = record(&[
            ("#| include: false\nfrom acme import company\n", &[]),
            (PL, std::slice::from_ref(&table)),
            ("print(1)\n", &[Output::Text("1\n".into())]),
        ]);
        let p = project_with(BOARD, Some(0), Some(&r));
        // `include: false` hides a cell; `echo: false` leaves its table; the last is code, then output.
        assert_eq!(
            blocks(&p),
            ["paragraph", "table", "code \"print(1)\"", "code \"1\""]
        );
        // Output leaves show no source byte; reaching one goes to the cell's start.
        let pl = BOARD.find("```{python}\n#| echo").unwrap();
        let cells: Vec<_> = p.leaves.iter().filter(|l| l.source.start == pl).collect();
        assert_eq!(cells.len(), 2, "a leaf per table cell: head and body");
        assert!(cells.iter().all(|l| p.outputs.contains(&l.key)));
        // The last cell's code is not an output; its printed text is.
        assert_eq!(p.outputs.len(), 3);
        assert!(cells.iter().all(|l| l.pieces.is_empty()));
        assert_eq!(cells[0].to_source(0), pl);
        assert_eq!(cells[0].to_leaf(pl + 3), None);
        // With the caret in it, the cell shows its code.
        let raw = project_with(BOARD, Some(pl + 2), Some(&r));
        assert!(blocks(&raw).contains(&"paragraph".to_string()));
        assert!(!blocks(&raw).contains(&"table".to_string()));
    }

    #[test]
    fn html_outputs_draw_their_table_or_a_notice() {
        let html = |h: &str| Output::Html {
            html: h.into(),
            live: None,
        };
        let r = record(&[(
            "print(1)\n",
            &[
                html("<script>window.PlotlyConfig = {};</script>"),
                html(
                    "<div><style>td {}</style><table><tr><td colspan=\"2\">T</td></tr><tr><th>a</th><th>b</th></tr><tr><td>1</td><td>2</td></tr></table></div>",
                ),
                html("<div class=\"plotly-graph-div\"></div><script>Plotly.newPlot()</script>"),
            ],
        )]);
        let p = project_with("x\n\n```{python}\nprint(1)\n```\n", Some(0), Some(&r));
        // The loader draws nothing; the table's title is a line above it.
        assert_eq!(
            blocks(&p),
            [
                "paragraph",
                "code \"print(1)\"",
                "paragraph",
                "table",
                "code \"Interactive HTML output: exports show it; live mode cannot.\""
            ]
        );
    }

    #[test]
    fn without_outputs_an_echo_false_cell_shows_its_code() {
        let p = project_with(BOARD, Some(0), None);
        assert_eq!(
            blocks(&p),
            [
                "paragraph",
                "code \"company.pl(year=2026)\"",
                "code \"print(1)\""
            ]
        );
        // An edited cell matches no output.
        let r = record(&[(
            "#| echo: false\ncompany.pl(year=2025)\n",
            &[Output::Text("old".into())],
        )]);
        assert_eq!(blocks(&project_with(BOARD, Some(0), Some(&r))), blocks(&p));
    }

    #[test]
    fn output_and_eval_options_hide_outputs() {
        let text = "x\n\n```{python}\n#| output: false\na = 1\n```\n\n```{python}\n#| eval: false\nb = 2\n```\n\n```{python}\n#| echo: false\n#| eval: false\nc = 3\n```\n";
        // A cell that does not run has no outputs, even if a response holds its code.
        let r = record(&[
            ("#| output: false\na = 1\n", &[Output::Text("A".into())]),
            ("#| eval: false\nb = 2\n", &[Output::Text("B".into())]),
        ]);
        assert_eq!(
            blocks(&project_with(text, Some(0), Some(&r))),
            ["paragraph", "code \"a = 1\"", "code \"b = 2\""]
        );
    }

    #[test]
    fn front_matter_defaults_apply_to_every_cell() {
        let text = "---\nexecute:\n  echo: false\n---\n\nx\n\n```{python}\n1\n```\n\n```{python}\n#| echo: true\n2\n```\n";
        let r = record(&[
            ("1\n", &[Output::Text("one".into())]),
            ("#| echo: true\n2\n", &[Output::Text("two".into())]),
        ]);
        assert_eq!(
            blocks(&project_with(text, None, Some(&r))),
            ["paragraph", "code \"one\"", "code \"2\"", "code \"two\""]
        );
    }

    #[test]
    fn option_lines_are_hidden_and_the_code_maps_to_its_source() {
        let text = "x\n\n```{python}\n#| label: a\nlet = 1\n```";
        let p = project(text, Some(0));
        assert_eq!(blocks(&p), ["paragraph", "code \"let = 1\""]);
        let leaf = p.leaves.last().unwrap();
        assert_eq!(leaf.to_source(0), text.find("let").unwrap());
        // In a plain fence, `#|` is code.
        let plain = "x\n\n```python\n#| label: a\n1\n```";
        assert_eq!(
            blocks(&project(plain, Some(0))),
            ["paragraph", "code \"#| label: a\\n1\""]
        );
    }

    #[test]
    fn the_carets_code_block_is_highlighted_code_between_raw_fences() {
        let text = "x\n\n```{python}\n#| echo: false\nprint(1)\n```";
        let head = text.find("print").unwrap();
        let p = project(text, Some(head));
        let seg = p.segments.last().unwrap();
        assert!(seg.raw);
        assert_eq!(
            blocks(&p),
            [
                "paragraph",
                "paragraph",
                "code \"#| echo: false\\nprint(1)\"",
                "paragraph"
            ]
        );
        let BlockNode::CodeBlock(code) = &seg.blocks[1] else {
            panic!("a code block")
        };
        assert_eq!(code.lang().as_deref(), Some("python"));
        // The code leaf's bytes are the source's, option lines included.
        let body = text.find("#|").unwrap();
        let leaf = p.leaves.iter().find(|l| l.source.contains(&head)).unwrap();
        assert_eq!(leaf.to_source(0), body);
        assert_eq!(leaf.to_leaf(head), Some(head - body));
        assert_eq!(leaf.source, body..text.rfind("\n```").unwrap());
    }

    #[test]
    fn an_unclosed_or_empty_fence_under_the_caret() {
        let open = "x\n\n```python\nabc\ndef";
        assert_eq!(
            blocks(&project(open, Some(open.len()))),
            ["paragraph", "paragraph", "code \"abc\\ndef\""]
        );
        let empty = "x\n\n```python\n```";
        assert_eq!(
            blocks(&project(empty, Some(empty.len()))),
            ["paragraph", "paragraph", "paragraph"]
        );
        let indented = "x\n\n    code";
        assert_eq!(
            blocks(&project(indented, Some(indented.len()))),
            ["paragraph", "paragraph"]
        );
    }

    #[test]
    fn a_local_image_is_one_atom_and_a_remote_one_is_text() {
        let text = "x\n\na ![p](img/p.png) b ![r](https://x.org/r.png)";
        let p = project(text, Some(0));
        let leaf = p.leaves.last().unwrap();
        // Rendered: "a " + atom (3 bytes) + " b " + "r".
        assert_eq!(leaf.to_leaf(text.find(" b").unwrap()), Some(5));
        // The remote image's alt text maps back to where it is written.
        assert_eq!(leaf.to_source(8), text.find("[r]").unwrap() + 1);
        assert!(has_scheme("https://x") && !has_scheme("c:/x") && !has_scheme("img/p.png"));
    }
}
