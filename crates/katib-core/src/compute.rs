//! Quarto code cells, the ipynb sent to a compute service, and the outputs it
//! returns (docs/dev/computations.md).
//!
//! A cell is a fence whose info string is `{lang}`. Python and R cells run unless
//! `eval: false`; each is tagged with its language, and the service runs each language in
//! its own kernel. A response is cached per note under `.katib/cache/compute/`. A cell
//! takes the outputs of the response cell with the same code, counting repeats in order, so
//! edits to the prose around a cell keep its output.

use std::{collections::HashMap, fs, io, ops::Range};

use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

mod html;

use crate::{
    Vault,
    md::{self, Kind, Node},
};

/// Under `.katib/`; ignored by git.
const CACHE: &str = "cache/compute";

/// The cell languages a compute service runs.
pub const LANGUAGES: [&str; 2] = ["python", "r"];

/// Whether a compute service runs cells of `lang`.
pub fn runs(lang: &str) -> bool {
    LANGUAGES.contains(&lang)
}

/// The Quarto cell options katib honours
/// ([execution options](https://quarto.org/docs/computations/execution-options.html)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Run the cell.
    pub eval: bool,
    /// Show its code.
    pub echo: bool,
    /// Show its outputs.
    pub output: bool,
    /// Show the cell at all; `false` hides code and outputs, and the cell still runs.
    pub include: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            eval: true,
            echo: true,
            output: true,
            include: true,
        }
    }
}

impl Options {
    /// Apply option `key: value`. Only YAML's `false` turns an option off, so values such as
    /// `echo: fenced`, `output: asis` and `eval: [1, 2]` leave it on.
    fn set(&mut self, key: &str, value: &str) {
        let value = value.split(" #").next().unwrap_or("").trim();
        let on = !matches!(value, "false" | "False" | "FALSE");
        match key.trim() {
            "eval" => self.eval = on,
            "echo" => self.echo = on,
            "output" => self.output = on,
            "include" => self.include = on,
            _ => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    /// Source bytes, fences included.
    pub range: Range<usize>,
    pub lang: String,
    pub code: String,
    pub options: Options,
    /// How many earlier cells that run hold the same code.
    pub occurrence: usize,
}

impl Cell {
    /// Whether a compute service runs this cell.
    pub fn executes(&self) -> bool {
        runs(&self.lang) && self.options.eval
    }
}

/// A cell output katib can draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    Markdown(String),
    /// A vault path, `/.katib/cache/compute/img/<sha256>.png`.
    Image(String),
    /// HTML (`text/html`): a table or an interactive chart. Exports carry `html` as a
    /// raw block; live mode draws `live`, markdown, or a notice when it is `None`.
    Html {
        html: String,
        live: Option<String>,
    },
    Text(String),
    Error(String),
}

/// One service response: each cell's code hash and outputs, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Record {
    cells: Vec<(String, Vec<Output>)>,
}

impl Record {
    /// The outputs for `code`'s `occurrence`-th cell, if the response holds it.
    pub fn outputs(&self, code: &str, occurrence: usize) -> Option<&[Output]> {
        let hash = sha256(code.as_bytes());
        self.cells
            .iter()
            .filter(|(h, _)| *h == hash)
            .nth(occurrence)
            .map(|(_, o)| o.as_slice())
    }
}

/// The language of a Quarto cell's info string: `{python}` and `{python echo=false}` give
/// `python`. `None` for a fence Quarto does not run: `python`, `{.python}`, `{{python}}`.
pub fn cell_lang(info: &str) -> Option<&str> {
    let inner = info.strip_prefix('{')?;
    let end = inner
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(inner.len());
    (end > 0).then(|| &inner[..end])
}

/// The language a fence's code is written in, for highlighting: `{python}`, `{.python}`,
/// `{{python}}` and `python` all give `python`, and `{=html}` gives `html`.
pub fn code_lang(info: &str) -> Option<&str> {
    let s = info.trim_start_matches('{').trim_start_matches(['.', '=']);
    let end = s
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '#')))
        .unwrap_or(s.len());
    (end > 0).then(|| &s[..end])
}

/// The byte length of `code`'s leading option lines: `#|`, or `//|`, `%%|` and `--|` for
/// languages whose comments start so.
pub fn options_len(code: &str) -> usize {
    code.split_inclusive('\n')
        .take_while(|l| option_line(l).is_some())
        .map(str::len)
        .sum()
}

/// The text of option line `line` after its `#|`, if it is one.
fn option_line(line: &str) -> Option<&str> {
    let l = line.trim_start();
    ["#|", "//|", "%%|", "--|"]
        .iter()
        .find_map(|p| l.strip_prefix(p))
}

/// `defaults` with `code`'s leading option lines applied. An indented line continues the
/// value before it, as in `#| fig-cap: |`, and is skipped.
fn cell_options(code: &str, mut defaults: Options) -> Options {
    for line in code.lines().map_while(option_line) {
        if line.starts_with("  ") || line.starts_with('\t') {
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            defaults.set(key, value);
        }
    }
    defaults
}

/// The options front matter `front` sets for every cell, under `execute:`: a block mapping
/// or a flow mapping (`execute: {echo: false}`). Other keys are ignored.
fn execute_defaults(front: &str) -> Options {
    let mut options = Options::default();
    let mut lines = front.lines();
    while let Some(line) = lines.next() {
        let Some(value) = line.strip_prefix("execute:") else {
            continue;
        };
        let value = value.trim();
        if let Some(flow) = value.strip_prefix('{').and_then(|v| v.strip_suffix('}')) {
            for pair in flow.split(',') {
                if let Some((key, value)) = pair.split_once(':') {
                    options.set(key, value);
                }
            }
            continue;
        }
        // The block's direct children share the first child's indentation.
        let mut indent = None;
        for line in lines.by_ref() {
            let trimmed = line.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let depth = line.len() - trimmed.len();
            if depth == 0 {
                break;
            }
            if *indent.get_or_insert(depth) == depth
                && let Some((key, value)) = trimmed.split_once(':')
            {
                options.set(key, value);
            }
        }
        break;
    }
    options
}

/// The code cells of `text`, from its parsed top-level `nodes`.
pub fn cells(text: &str, nodes: &[Node]) -> Vec<Cell> {
    let defaults = match nodes.first() {
        Some(n) if n.kind == Kind::FrontMatter => execute_defaults(&text[n.range.clone()]),
        _ => Options::default(),
    };
    let mut seen: HashMap<String, usize> = HashMap::new();
    nodes
        .iter()
        .filter_map(|n| match &n.kind {
            Kind::CodeBlock {
                lang: Some(info),
                value,
            } => {
                let mut cell = Cell {
                    range: n.range.clone(),
                    lang: cell_lang(info)?.to_owned(),
                    code: value.clone(),
                    options: cell_options(value, defaults),
                    occurrence: 0,
                };
                // Only cells that run are in a response, so only they count.
                if cell.executes() {
                    let n = seen.entry(cell.code.clone()).or_default();
                    cell.occurrence = *n;
                    *n += 1;
                }
                Some(cell)
            }
            _ => None,
        })
        .collect()
}

/// The code cells of `text`.
pub fn note_cells(text: &str) -> Vec<Cell> {
    cells(text, &md::parse(text))
}

/// The ipynb a service runs: the cells that execute, in order, without outputs, each with
/// its language in `metadata.language`. The kernelspec names the first cell's language.
pub fn notebook(cells: &[Cell]) -> String {
    let run: Vec<&Cell> = cells.iter().filter(|c| c.executes()).collect();
    let kernelspec = match run.first().map(|c| c.lang.as_str()) {
        Some("r") => json!({"name": "ir", "display_name": "R", "language": "R"}),
        _ => json!({"name": "python3", "display_name": "Python 3", "language": "python"}),
    };
    let cells: Vec<Value> = run
        .iter()
        .map(|c| {
            json!({
                "cell_type": "code",
                "execution_count": null,
                "metadata": {"language": c.lang},
                "outputs": [],
                "source": c.code,
            })
        })
        .collect();
    json!({
        "nbformat": 4,
        "nbformat_minor": 5,
        "metadata": {"kernelspec": kernelspec},
        "cells": cells,
    })
    .to_string()
}

/// Read a response ipynb, writing its images under the cache.
pub fn read_record(vault: &Vault, ipynb: &str) -> Result<Record, String> {
    let nb: Value = serde_json::from_str(ipynb).map_err(|e| format!("not an ipynb: {e}"))?;
    let cells = nb["cells"].as_array().ok_or("an ipynb without cells")?;
    let mut record = Record::default();
    for cell in cells.iter().filter(|c| c["cell_type"] == "code") {
        let code = text(&cell["source"]);
        let outputs = cell["outputs"]
            .as_array()
            .map(|o| o.iter().filter_map(|o| output(vault, o)).collect())
            .unwrap_or_default();
        record.cells.push((sha256(code.as_bytes()), outputs));
    }
    Ok(record)
}

/// Keep `ipynb` as note `id`'s last response.
pub fn store(vault: &Vault, id: &str, ipynb: &str) -> io::Result<()> {
    let dir = vault.katib_dir().map_err(io::Error::other)?.join(CACHE);
    crate::write_atomic(&dir.join(cache_name(id)), ipynb)
}

/// Note `id`'s last response, if one is cached and readable.
pub fn load(vault: &Vault, id: &str) -> Option<Record> {
    let path = vault.root().join(".katib").join(CACHE).join(cache_name(id));
    read_record(vault, &fs::read_to_string(path).ok()?).ok()
}

/// `url` as a service base URL, without a trailing `/`. Plain `http` only to this machine,
/// since a request carries the note's code and the access token.
pub fn check_url(url: &str) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    if url.contains(char::is_whitespace) {
        return Err(format!("{url}: not a URL"));
    }
    let parsed = url::Url::parse(url).map_err(|e| format!("{url}: not a URL ({e})"))?;
    let tls = match parsed.scheme() {
        "https" => true,
        "http" => false,
        _ => return Err(format!("{url}: a compute URL starts with https://")),
    };
    let host = parsed.host_str().unwrap_or("");
    if host.is_empty() {
        return Err(format!("{url}: not a URL"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(format!("{url}: a compute URL cannot carry credentials"));
    }
    if !tls && !matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
        return Err(format!(
            "{url}: use https:// for a service on another machine"
        ));
    }
    Ok(url.to_owned())
}

fn cache_name(id: &str) -> String {
    format!("{}.ipynb", sha256(id.as_bytes()))
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// An ipynb multiline string: a string, or an array of lines.
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

/// The first form of output `o` katib draws: markdown, then an image, then text.
fn output(vault: &Vault, o: &Value) -> Option<Output> {
    match o["output_type"].as_str()? {
        "stream" => Some(Output::Text(text(&o["text"]))),
        "error" => Some(Output::Error(format!(
            "{}: {}",
            o["ename"].as_str().unwrap_or("Error"),
            o["evalue"].as_str().unwrap_or("")
        ))),
        "execute_result" | "display_data" => {
            let data = &o["data"];
            if !data["text/markdown"].is_null() {
                return Some(Output::Markdown(text(&data["text/markdown"])));
            }
            let image = [("image/png", "png"), ("image/svg+xml", "svg")]
                .into_iter()
                .find(|(mime, _)| !data[*mime].is_null());
            if let Some((mime, ext)) = image {
                let raw = text(&data[mime]);
                let bytes = if ext == "png" {
                    let clean: String = raw.split_whitespace().collect();
                    base64::engine::general_purpose::STANDARD
                        .decode(clean)
                        .ok()?
                } else {
                    raw.into_bytes()
                };
                return image_file(vault, &bytes, ext).ok().map(Output::Image);
            }
            // Before plain text, which for an HTML object is often its Python repr.
            if !data["text/html"].is_null() {
                let html = text(&data["text/html"]);
                let live = html::live_markdown(&html);
                return Some(Output::Html { html, live });
            }
            (!data["text/plain"].is_null()).then(|| Output::Text(text(&data["text/plain"])))
        }
        _ => None,
    }
}

/// Write `bytes` once, named by their hash; return its vault path.
fn image_file(vault: &Vault, bytes: &[u8], ext: &str) -> io::Result<String> {
    let name = format!("{}.{ext}", sha256(bytes));
    let dir = vault
        .katib_dir()
        .map_err(io::Error::other)?
        .join(CACHE)
        .join("img");
    let path = dir.join(&name);
    if !path.exists() {
        crate::attach::write_bytes(&path, bytes)?;
    }
    Ok(format!("/.katib/{CACHE}/img/{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TempDir;

    const NOTE: &str = "# Board\n\n```{python}\n#| include: false\nfrom acme_reports import company\n```\n\nText.\n\n```{python}\ncompany.profitloss(year=2026)\n```\n\n```{python}\ncompany.profitloss(year=2026)\n```\n\n```python\nnot a cell\n```\n";

    fn options(cells: &[Cell]) -> Vec<(bool, bool, bool, bool)> {
        cells
            .iter()
            .map(|c| {
                let o = c.options;
                (o.eval, o.echo, o.output, o.include)
            })
            .collect()
    }

    #[test]
    fn languages_come_from_braces_only() {
        assert_eq!(cell_lang("{python}"), Some("python"));
        assert_eq!(cell_lang("{r"), Some("r"));
        assert_eq!(cell_lang("python"), None);
        assert_eq!(cell_lang("{.python}"), None);
        assert_eq!(cell_lang("{{python}}"), None);
        assert_eq!(cell_lang("{}"), None);
    }

    #[test]
    fn every_fence_form_names_its_code_language() {
        for info in ["{python}", "{python", "{.python}", "{{python}}", "python"] {
            assert_eq!(code_lang(info), Some("python"), "{info}");
        }
        assert_eq!(code_lang("{=html}"), Some("html"));
        assert_eq!(code_lang("c++"), Some("c++"));
        assert_eq!(code_lang("{}"), None);
    }

    #[test]
    fn cells_are_braced_fences_counted_by_code() {
        let cells = note_cells(NOTE);
        let counted: Vec<_> = cells
            .iter()
            .map(|c| (c.lang.as_str(), c.occurrence))
            .collect();
        assert_eq!(counted, [("python", 0), ("python", 0), ("python", 1)]);
        assert_eq!(
            &NOTE[cells[1].range.clone()],
            "```{python}\ncompany.profitloss(year=2026)\n```"
        );
        assert_eq!(
            options(&cells)[0],
            (true, true, true, false),
            "include: false"
        );
    }

    #[test]
    fn leading_option_lines_set_options() {
        let text = "```{python}\n#| echo: false\n#| output: False # hidden\n#| fig-cap: |\n#|   eval: false\nx = 1\n#| eval: false\n```\n\n```{r}\n#| eval: false\n#| include: \"false\"\n1\n```\n\n```{mermaid}\n%%| echo: false\ngraph TD\n```\n\n```{python}\n#| echo: fenced\n#| eval: [1, 2]\n1\n```\n";
        assert_eq!(
            options(&note_cells(text)),
            [
                // An indented continuation and a line after the code set nothing.
                (true, false, false, true),
                // A quoted "false" is a string, not false.
                (false, true, true, true),
                (true, false, true, true),
                (true, true, true, true),
            ]
        );
        assert_eq!(
            options_len("#| echo: false\n//| a: b\nx = 1\n#| eval: false\n"),
            24
        );
    }

    #[test]
    fn front_matter_sets_defaults_cells_override() {
        let block = "---\ntitle: T\nexecute:\n  echo: false\n  # a comment\n  output: false\n  nested:\n    eval: false\nformat: html\n---\n\n```{python}\n1\n```\n\n```{python}\n#| echo: true\n2\n```\n";
        assert_eq!(
            options(&note_cells(block)),
            [(true, false, false, true), (true, true, false, true)]
        );
        let flow = "---\nexecute: {eval: false, include: false}\n---\n\n```{r}\n1\n```\n";
        assert_eq!(options(&note_cells(flow)), [(false, true, true, false)]);
        // `execute` under another key is not the document's.
        let nested =
            "---\nformat:\n  html:\n    execute:\n      echo: false\n---\n\n```{r}\n1\n```\n";
        assert_eq!(options(&note_cells(nested)), [(true, true, true, true)]);
    }

    #[test]
    fn only_cells_that_run_are_sent_and_counted() {
        let text = "```{python}\n#| eval: false\n1\n```\n\n```{python}\n1\n```\n\n```{bash}\nls\n```\n\n```{python}\n1\n```\n";
        let cells = note_cells(text);
        let run: Vec<_> = cells.iter().map(|c| (c.executes(), c.occurrence)).collect();
        assert_eq!(run, [(false, 0), (true, 0), (false, 0), (true, 1)]);
        let nb: Value = serde_json::from_str(&notebook(&cells)).unwrap();
        assert_eq!(nb["cells"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn the_notebook_tags_each_cell_with_its_language() {
        let text = "```{r}\n#| include: false\nlibrary(a)\n```\n\n```{python}\n#| include: false\nimport b\n```\n\n```{bash}\nls\n```\n";
        let nb: Value = serde_json::from_str(&notebook(&note_cells(text))).unwrap();
        assert_eq!(nb["metadata"]["kernelspec"]["name"], "ir");
        let langs: Vec<_> = nb["cells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["metadata"]["language"].clone())
            .collect();
        assert_eq!(langs, ["r", "python"]);
    }

    #[test]
    fn the_notebook_holds_python_and_r_cells_only() {
        let text = format!("{NOTE}```{{r}}\n1\n```\n\n```{{bash}}\nls\n```\n");
        let nb: Value = serde_json::from_str(&notebook(&note_cells(&text))).unwrap();
        assert_eq!(nb["nbformat"], 4);
        let cells = nb["cells"].as_array().unwrap();
        assert_eq!(cells.len(), 4);
        assert_eq!(cells[1]["source"], "company.profitloss(year=2026)\n");
        assert_eq!(cells[3]["metadata"]["language"], "r");
        assert_eq!(nb["metadata"]["kernelspec"]["name"], "python3");
    }

    #[test]
    fn outputs_match_by_code_and_occurrence() {
        let dir = TempDir::new("compute-record");
        let vault = Vault::open(&dir.0).unwrap();
        let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG fake");
        let ipynb = json!({"cells": [
            {"cell_type": "code", "source": ["a(", "1)\n"], "outputs": [
                {"output_type": "execute_result", "data": {"text/markdown": "| x |\n|---|\n| 1 |", "text/plain": "T"}},
            ]},
            {"cell_type": "code", "source": "a(1)\n", "outputs": [
                {"output_type": "stream", "name": "stdout", "text": ["hi\n"]},
                {"output_type": "display_data", "data": {"image/png": png, "text/plain": "<Figure>"}},
                {"output_type": "display_data", "data": {"text/html": ["<b>", "x</b>"], "text/plain": "B"}},
                {"output_type": "error", "ename": "KeyError", "evalue": "'x'", "traceback": []},
            ]},
        ]})
        .to_string();
        let record = read_record(&vault, &ipynb).unwrap();
        assert_eq!(
            record.outputs("a(1)\n", 0),
            Some(&[Output::Markdown("| x |\n|---|\n| 1 |".into())][..])
        );
        let second = record.outputs("a(1)\n", 1).unwrap();
        assert_eq!(second[0], Output::Text("hi\n".into()));
        let Output::Image(path) = &second[1] else {
            panic!("an image")
        };
        assert!(path.starts_with("/.katib/cache/compute/img/") && path.ends_with(".png"));
        assert_eq!(fs::read(dir.0.join(&path[1..])).unwrap(), b"\x89PNG fake");
        assert_eq!(
            second[2],
            Output::Html {
                html: "<b>x</b>".into(),
                live: None
            }
        );
        assert_eq!(second[3], Output::Error("KeyError: 'x'".into()));
        assert_eq!(record.outputs("a(1)\n", 2), None);
        assert_eq!(record.outputs("b()\n", 0), None);

        store(&vault, "board", &ipynb).unwrap();
        assert_eq!(load(&vault, "board"), Some(record));
        assert_eq!(load(&vault, "other"), None);
        assert!(read_record(&vault, "nope").is_err());
    }

    #[test]
    fn urls_need_tls_off_this_machine() {
        assert_eq!(
            check_url("https://c.example.com/").unwrap(),
            "https://c.example.com"
        );
        assert!(check_url("http://127.0.0.1:8765").is_ok());
        assert!(check_url("http://localhost:1/x").is_ok());
        assert!(check_url("http://[::1]:8765").is_ok());
        assert!(check_url("http://c.example.com").is_err());
        assert!(check_url("http://localhost.evil.com").is_err());
        assert!(check_url("http://localhost:80@evil.com").is_err());
        assert!(check_url("http://user:pass@localhost:80@evil.com/x").is_err());
        assert!(check_url("http://127.0.0.1@evil.com").is_err());
        assert!(check_url("http://[::1]@evil.com").is_err());
        assert!(check_url("http://user@localhost").is_err());
        assert!(check_url("https://:pass@c.example.com").is_err());
        assert!(check_url("ftp://x").is_err());
        assert!(check_url("https://").is_err());
    }
}
