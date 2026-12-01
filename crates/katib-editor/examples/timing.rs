//! Time `project` on a note of about 32 KiB, and the syntax highlighting of
//! its code blocks. `cargo run --release -p katib-editor --example timing`

use std::{sync::LazyLock, time::Instant};

use gpui_kit::base::text::editor_host::BlockNode;
use syntect::{
    parsing::{ParseState, ScopeStack, SyntaxSet},
    util::LinesWithEndings,
};

/// The syntax set gpui-component's syntect backend loads.
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

const PROSE: &str = "## Section\n\nA paragraph with **bold**, *italic*, `code`, a [link](x.md) and [[Page|wiki]] links, long enough to wrap once or twice in a window.\n\n- item one\n- item two with **bold**\n  - nested item\n\n```rust\nfn main() {}\n```\n\n";

const CELLS: &str = "## Section\n\nSome prose between cells.\n\n```{python}\nimport pandas as pd\ndf = pd.DataFrame({\"a\": [1, 2, 3], \"b\": [4.0, 5.5, 6.25]})\nfor i, row in df.iterrows():\n    print(f\"{i}: {row['a'] * row['b']:.2f}\")\n```\n\n```{r}\nx <- c(1, 2, 3)\ny <- x^2 + rnorm(3)\nsummary(lm(y ~ x))\n```\n\n";

fn main() {
    for (name, unit) in [("prose", PROSE), ("cells", CELLS)] {
        let text = unit.repeat(32 * 1024 / unit.len() + 1);
        println!("{name} note, {} bytes:", text.len());
        run(&text);
    }
}

fn run(text: &str) {
    let runs = 200;
    let heads: Vec<usize> = (0..runs)
        .map(|i| {
            let head = (i * 7919) % text.len();
            (0..=head)
                .rev()
                .find(|&h| text.is_char_boundary(h))
                .unwrap()
        })
        .collect();
    let parse = time(runs, |_| {
        std::hint::black_box(katib_core::md::parse(text));
    });
    report("md::parse alone", &parse);
    let project = time(runs, |i| {
        std::hint::black_box(katib_editor::project(text, Some(heads[i])));
    });
    report("project", &project);

    // A first render highlights every code block off the caret.
    LazyLock::force(&SYNTAXES);
    let all = code_blocks(&katib_editor::project(text, Some(heads[0])));
    let known = all
        .iter()
        .filter(|(l, _)| SYNTAXES.find_syntax_by_token(l).is_some())
        .count();
    let first = time(runs, |_| {
        for (lang, code) in &all {
            std::hint::black_box(highlight(lang, code));
        }
    });
    report(
        &format!(
            "first render: highlight {} blocks ({known} with a syntax)",
            all.len()
        ),
        &first,
    );

    // Typing one character at the caret: `reproject` from the projection before
    // it, then highlight only the blocks it could not reuse.
    let edits: Vec<(String, katib_editor::Projection)> = heads
        .iter()
        .map(|&h| {
            let mut edited = text.to_owned();
            edited.insert(h, 'a');
            (edited, katib_editor::project(text, Some(h)))
        })
        .collect();
    let mut after = Vec::with_capacity(runs);
    let reproject = time(runs, |i| {
        let (edited, prev) = &edits[i];
        after.push(katib_editor::reproject(
            edited,
            Some(heads[i] + 1),
            None,
            prev,
        ));
    });
    report("edit: reproject", &reproject);
    let mut reused = (0, 0);
    let fresh: Vec<Vec<(String, String)>> = after
        .iter()
        .zip(&edits)
        .map(|(p, (_, prev))| {
            let (blocks, old) = (code_blocks(p), code_blocks(prev));
            reused.0 += p.reused;
            reused.1 += blocks.len();
            blocks.into_iter().filter(|b| !old.contains(b)).collect()
        })
        .collect();
    let edit_highlight = time(runs, |i| {
        for (lang, code) in &fresh[i] {
            std::hint::black_box(highlight(lang, code));
        }
    });
    report(
        &format!(
            "edit: highlight unreused blocks ({} of {} reused)",
            reused.0, reused.1
        ),
        &edit_highlight,
    );
}

/// The language and code of each top-level code block with a language.
fn code_blocks(p: &katib_editor::Projection) -> Vec<(String, String)> {
    p.segments
        .iter()
        .flat_map(|s| &s.blocks)
        .filter_map(|b| match b {
            BlockNode::CodeBlock(c) => Some((c.lang()?.to_string(), c.code().to_string())),
            _ => None,
        })
        .collect()
}

/// The parse `highlight_code` runs: syntect line by line, tracking scopes.
fn highlight(lang: &str, code: &str) -> usize {
    let Some(syntax) = SYNTAXES.find_syntax_by_token(lang) else {
        return 0;
    };
    let mut state = ParseState::new(syntax);
    let mut scopes = ScopeStack::new();
    let mut spans = 0;
    for line in LinesWithEndings::from(code) {
        if let Ok(ops) = state.parse_line(line, &SYNTAXES) {
            for (_, op) in ops {
                let _ = scopes.apply(&op);
                spans += 1;
            }
        }
    }
    spans
}

fn time(runs: usize, mut f: impl FnMut(usize)) -> Vec<f64> {
    let mut times: Vec<f64> = (0..runs)
        .map(|i| {
            let t = Instant::now();
            f(i);
            t.elapsed().as_secs_f64() * 1000.
        })
        .collect();
    times.sort_by(f64::total_cmp);
    times
}

fn report(label: &str, t: &[f64]) {
    let n = t.len();
    println!(
        "  {label}: median {:.2} ms, p95 {:.2} ms, max {:.2} ms",
        t[n / 2],
        t[n * 95 / 100],
        t[n - 1]
    );
}
