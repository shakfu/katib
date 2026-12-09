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

/// `table` as a markdown table. A row of one cell spanning the table, such as a Great
/// Tables title or source note, becomes a bold line above or below it.
fn table_markdown(table: ElementRef) -> String {
    let tr = Selector::parse("tr").expect("a valid selector");
    // Rows of this table, not of one nested in it, as (text, span) cells.
    let rows: Vec<Vec<(String, usize)>> = table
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
                .map(|c| {
                    let text = c.text().collect::<Vec<_>>().join(" ");
                    let span = c.attr("colspan").and_then(|s| s.parse().ok()).unwrap_or(1);
                    (
                        escape(&text.split_whitespace().collect::<Vec<_>>().join(" ")),
                        span,
                    )
                })
                .collect()
        })
        .collect();
    let width = rows
        .iter()
        .filter(|r| r.len() > 1)
        .map(|r| r.iter().map(|(_, s)| s).sum::<usize>())
        .max()
        .unwrap_or(1);
    let (mut above, mut grid, mut below) = (Vec::new(), Vec::new(), Vec::new());
    for row in rows {
        match &row[..] {
            [] => {}
            [(text, _)] if width > 1 => {
                if !text.is_empty() {
                    let lines = if grid.is_empty() {
                        &mut above
                    } else {
                        &mut below
                    };
                    lines.push(format!("**{text}**"));
                }
            }
            cells => {
                let mut line: Vec<&str> = Vec::new();
                for (text, span) in cells {
                    line.push(text);
                    line.extend(std::iter::repeat_n("", span.saturating_sub(1)));
                }
                line.resize(width, "");
                grid.push(format!("| {} |", line.join(" | ")));
            }
        }
    }
    if !grid.is_empty() {
        grid.insert(1, format!("|{}", "---|".repeat(width)));
    }
    let table = grid.join("\n");
    [above.join("\n\n"), table, below.join("\n\n")]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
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
<tr class="gt_heading"><td colspan="2" class="gt_subtitle"></td></tr>
<tr class="gt_col_headings"><th>region</th><th>revenue</th></tr>
</thead><tbody>
<tr><td>North</td><td>$1,234.50</td></tr>
<tr><td>South | *x*</td><td>$987.25</td></tr>
</tbody><tfoot><tr><td colspan="2">Source: ledger</td></tr></tfoot></table></div>"#;
        assert_eq!(
            live_markdown(html).unwrap(),
            "**Revenue by region**\n\n\
             | region | revenue |\n|---|---|\n| North | $1,234.50 |\n| South \\| \\*x\\* | $987.25 |\n\n\
             **Source: ledger**"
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
