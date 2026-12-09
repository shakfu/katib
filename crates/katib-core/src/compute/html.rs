//! What live mode draws for an HTML output. Exports keep the HTML itself.

use scraper::{ElementRef, Html, Node, Selector};

/// What live mode draws for `html`: its first table as markdown, or `""` when it shows
/// nothing (a script loader). `None` when live mode cannot draw it: an interactive chart.
pub(super) fn live_markdown(html: &str) -> Option<String> {
    let doc = Html::parse_fragment(html);
    let table = Selector::parse("table").expect("a valid selector");
    match doc.select(&table).next() {
        Some(table) => Some(table_markdown(table)),
        None => blank(&doc).then(String::new),
    }
}

/// Elements that draw nothing; `html` wraps a parsed fragment.
const HIDDEN: [&str; 6] = ["html", "script", "style", "link", "meta", "noscript"];

/// Whether `doc` holds only hidden elements and white space.
fn blank(doc: &Html) -> bool {
    doc.root_element().descendants().all(|n| match n.value() {
        Node::Element(e) => HIDDEN.contains(&e.name()),
        Node::Text(t) => {
            t.trim().is_empty()
                || n.parent()
                    .and_then(|p| p.value().as_element())
                    .is_some_and(|e| HIDDEN.contains(&e.name()))
        }
        _ => true,
    })
}

/// A table cell: its text as markdown, the columns it spans, and its alignment.
struct Cell {
    text: String,
    span: usize,
    align: Option<&'static str>,
    /// Great Tables' class for a title, subtitle or note row.
    plain: bool,
}

/// `table` as a markdown table, with each column aligned as its first aligned cell is.
/// A row of one cell spanning the table becomes a line: above or below it (a Great
/// Tables title, bold, or its subtitle or source note), or a bold row of its own between
/// body rows (a group heading).
fn table_markdown(table: ElementRef) -> String {
    let tr = Selector::parse("tr").expect("a valid selector");
    // Rows of this table, not of one nested in it.
    let rows: Vec<Vec<Cell>> = table
        .select(&tr)
        .filter(|row| {
            row.ancestors()
                .filter_map(ElementRef::wrap)
                .find(|e| e.value().name() == "table")
                .is_some_and(|t| t.id() == table.id())
        })
        .map(|row| {
            row.children()
                .filter_map(ElementRef::wrap)
                .filter(|c| matches!(c.value().name(), "th" | "td"))
                .map(cell)
                .collect()
        })
        .collect();
    let width = rows
        .iter()
        .filter(|r| r.len() > 1)
        .map(|r| r.iter().map(|c| c.span).sum::<usize>())
        .max()
        .unwrap_or(1);
    let spanning = |row: &[Cell]| width > 1 && row.len() == 1;
    let first = rows.iter().position(|r| !r.is_empty() && !spanning(r));
    let last = rows.iter().rposition(|r| !r.is_empty() && !spanning(r));
    let mut aligns: Vec<Option<&str>> = vec![None; width];
    let (mut above, mut grid, mut below) = (Vec::new(), Vec::new(), Vec::new());
    for (i, row) in rows.iter().enumerate() {
        let mut line: Vec<String> = Vec::new();
        match &row[..] {
            [] => continue,
            [c] if spanning(row) => {
                if c.text.is_empty() {
                    continue;
                }
                let text = if c.plain {
                    c.text.clone()
                } else {
                    bold(&c.text)
                };
                match (first, last) {
                    (Some(f), _) if i < f => above.push(text),
                    (None, _) => above.push(text),
                    (_, Some(l)) if i > l => below.push(text),
                    _ => line.push(bold(&c.text)),
                }
                if line.is_empty() {
                    continue;
                }
            }
            cells => {
                for c in cells {
                    if let Some(a) = aligns.get_mut(line.len()) {
                        *a = a.or(c.align);
                    }
                    line.push(c.text.clone());
                    line.extend(std::iter::repeat_n(String::new(), c.span.saturating_sub(1)));
                }
            }
        }
        line.resize(width, String::new());
        grid.push(format!("| {} |", line.join(" | ")));
    }
    if !grid.is_empty() {
        let rule: String = aligns
            .iter()
            .map(|a| match a {
                Some("right") => "---:|",
                Some("center") => ":---:|",
                Some("left") => ":---|",
                _ => "---|",
            })
            .collect();
        grid.insert(1, format!("|{rule}"));
    }
    let table = grid.join("\n");
    [above.join("\n\n"), table, below.join("\n\n")]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn cell(c: ElementRef) -> Cell {
    let style = c
        .attr("style")
        .unwrap_or("")
        .replace(' ', "")
        .to_lowercase();
    let classes: Vec<&str> = c.value().classes().collect();
    let align = ["left", "center", "right"].into_iter().find(|a| {
        classes.contains(&format!("gt_{a}").as_str())
            || c.attr("align").is_some_and(|v| v.eq_ignore_ascii_case(a))
            || style.contains(&format!("text-align:{a}"))
    });
    let mut text = inline(c).split_whitespace().collect::<Vec<_>>().join(" ");
    if style.contains("font-style:italic") {
        text = emphasis(&text, "*");
    }
    if style.contains("font-weight:bold") || style.contains("font-weight:700") {
        text = bold(&text);
    }
    Cell {
        text,
        span: c.attr("colspan").and_then(|s| s.parse().ok()).unwrap_or(1),
        align,
        plain: classes
            .iter()
            .any(|c| matches!(*c, "gt_subtitle" | "gt_sourcenote" | "gt_footnote")),
    }
}

/// An element's text as markdown: escaped, with bold and italic kept.
fn inline(el: ElementRef) -> String {
    let mut out = String::new();
    for child in el.children() {
        match child.value() {
            Node::Text(t) => out.push_str(&escape(t)),
            Node::Element(e) if HIDDEN.contains(&e.name()) => {}
            Node::Element(e) => {
                let inner = ElementRef::wrap(child).map(inline).unwrap_or_default();
                out.push_str(&match e.name() {
                    "b" | "strong" => bold(&inner),
                    "i" | "em" => emphasis(&inner, "*"),
                    "br" => " ".into(),
                    // A block's text is apart from its neighbours'; an inline's is not.
                    "div" | "p" | "li" | "ul" | "ol" | "table" | "tr" | "td" | "th" => {
                        format!(" {inner} ")
                    }
                    _ => inner,
                });
            }
            _ => {}
        }
    }
    out
}

fn bold(text: &str) -> String {
    emphasis(text, "**")
}

/// `text` between `marks`, which must touch its first and last characters to apply.
fn emphasis(text: &str, marks: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        text
    } else {
        format!("{marks}{text}{marks}")
    }
}

/// `text` with markdown's inline syntax escaped, so a cell shows as written.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\`*_[]<>|".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::live_markdown;

    #[test]
    fn a_great_tables_table_keeps_its_title_values_and_notes() {
        // The structure Great Tables 1.3 writes, cut down.
        let html = r#"<div id="abc"><style>#abc .gt_table { color: red; }</style>
<table class="gt_table"><thead>
<tr class="gt_heading"><td colspan="2" class="gt_title">Revenue by region</td></tr>
<tr class="gt_heading"><td colspan="2" class="gt_subtitle">In <em>dollars</em></td></tr>
<tr class="gt_col_headings"><th class="gt_left">region</th><th class="gt_right">revenue</th></tr>
</thead><tbody>
<tr class="gt_group_heading_row"><th colspan="2" class="gt_group_heading">Group</th></tr>
<tr><td>North</td><td style="font-weight: bold">$1,234.50</td></tr>
<tr><td>South | *x*</td><td><span>$987</span>.25</td></tr>
</tbody><tfoot><tr><td colspan="2" class="gt_sourcenote">Source: ledger</td></tr></tfoot></table></div>"#;
        assert_eq!(
            live_markdown(html).unwrap(),
            "**Revenue by region**\n\nIn *dollars*\n\n\
             | region | revenue |\n|:---|---:|\n| **Group** |  |\n| North | **$1,234.50** |\n| South \\| \\*x\\* | $987.25 |\n\n\
             Source: ledger"
        );
    }

    #[test]
    fn a_dataframe_keeps_its_index_and_spans() {
        let html = "<table><thead><tr><th></th><th colspan=\"2\">both</th></tr>\
                    <tr><th></th><th>a</th><th>b</th></tr></thead>\
                    <tbody><tr><th>0</th><td>1</td><td><table><tr><td>in</td></tr></table></td></tr></tbody></table>";
        assert_eq!(
            live_markdown(html).unwrap(),
            "|  | both |  |\n|---|---|---|\n|  | a | b |\n| 0 | 1 | in |"
        );
    }

    #[test]
    fn a_loader_draws_nothing_and_a_chart_cannot_draw() {
        let loader = "<script type=\"text/javascript\">window.PlotlyConfig = {};</script>\n\
                      <script src=\"https://cdn.plot.ly/plotly.min.js\"></script>";
        assert_eq!(live_markdown(loader).as_deref(), Some(""));
        let chart = "<div><div id=\"f\" class=\"plotly-graph-div\" style=\"height:525px\"></div>\
                     <script>Plotly.newPlot(\"f\", [])</script></div>";
        assert_eq!(live_markdown(chart), None);
        assert_eq!(live_markdown("<b>bold</b>"), None);
    }
}
