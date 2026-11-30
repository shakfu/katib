//! Quarto code cells, the ipynb sent to a compute service, and the outputs it
//! returns (docs/dev/computations.md).
//!
//! Python and R cells run; each is tagged with its language, and the service
//! runs each language in its own kernel. A response is cached per note under `.katib/cache/compute/`. A cell takes
//! the outputs of the response cell with the same code, counting repeats in
//! order, so edits to the prose around a cell keep its output.

pub mod query;

use std::{collections::HashMap, fs, io, ops::Range};

use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellKind {
    /// Hidden by `#| include: false`, holding only imports (Python) or `library()` calls (R).
    Setup,
    /// One call with literal arguments. In Python, on a name a setup cell imports; in R,
    /// in a note whose setup cell loads a package, since `library()` attaches every export
    /// and base functions need none. The service checks R calls against its packages.
    Query,
    Plain,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    /// Source bytes, fences included.
    pub range: Range<usize>,
    pub lang: String,
    pub code: String,
    pub kind: CellKind,
    /// How many earlier cells hold the same code.
    pub occurrence: usize,
}

/// A cell output katib can draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    Markdown(String),
    /// A vault path, `/.katib/cache/compute/img/<sha256>.png`.
    Image(String),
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
/// `python`. `None` for a plain fence such as `python`, which Quarto does not run.
pub fn cell_lang(info: &str) -> Option<&str> {
    let inner = info.strip_prefix('{')?;
    let end = inner
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(inner.len());
    (end > 0).then(|| &inner[..end])
}

/// The code cells among a note's parsed top-level `nodes`.
pub fn cells(nodes: &[Node]) -> Vec<Cell> {
    let mut out: Vec<Cell> = nodes
        .iter()
        .filter_map(|n| match &n.kind {
            Kind::CodeBlock {
                lang: Some(info),
                value,
            } => Some(Cell {
                range: n.range.clone(),
                lang: cell_lang(info)?.to_owned(),
                code: value.clone(),
                kind: CellKind::Plain,
                occurrence: 0,
            }),
            _ => None,
        })
        .collect();
    let (mut names, mut packages) = (Vec::new(), Vec::new());
    for cell in out.iter_mut().filter(|c| runs(&c.lang)) {
        if let Some(imported) = setup_imports(&cell.lang, &cell.code) {
            cell.kind = CellKind::Setup;
            if cell.lang == "r" {
                packages.extend(imported);
            } else {
                names.extend(imported);
            }
        }
    }
    for cell in &mut out {
        let code = body(&cell.code);
        let root = query_root(&code, cell.lang == "r");
        let query = match cell.lang.as_str() {
            "python" => root.is_some_and(|root| names.iter().any(|n| n == root)),
            "r" => !packages.is_empty() && root.is_some(),
            _ => false,
        };
        if cell.kind == CellKind::Plain && query {
            cell.kind = CellKind::Query;
        }
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    for cell in &mut out {
        let n = seen.entry(cell.code.clone()).or_default();
        cell.occurrence = *n;
        *n += 1;
    }
    out
}

/// The code cells of `text`.
pub fn note_cells(text: &str) -> Vec<Cell> {
    cells(&md::parse(text))
}

/// Whether katib runs `cells` without being asked: some Python or R cell exists, and each
/// is a setup or query cell. A plain cell is code from wherever the note was written.
pub fn auto_runs(cells: &[Cell]) -> bool {
    let mut run = cells.iter().filter(|c| runs(&c.lang)).peekable();
    run.peek().is_some() && run.all(|c| c.kind != CellKind::Plain)
}

/// The ipynb a service runs: the Python and R cells, in order, without outputs, each with
/// its language in `metadata.language`. The kernelspec names the first cell's language.
pub fn notebook(cells: &[Cell]) -> String {
    let run: Vec<&Cell> = cells.iter().filter(|c| runs(&c.lang)).collect();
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
    let (rest, tls) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
        (Some(rest), _) => (rest, true),
        (_, Some(rest)) => (rest, false),
        _ => return Err(format!("{url}: a compute URL starts with https://")),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.split(':').next().unwrap_or(""),
    };
    if host.is_empty() || url.contains(char::is_whitespace) {
        return Err(format!("{url}: not a URL"));
    }
    if !tls && !matches!(host, "localhost" | "127.0.0.1" | "::1") {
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
            if !data["text/plain"].is_null() {
                return Some(Output::Text(text(&data["text/plain"])));
            }
            (!data["text/html"].is_null())
                .then(|| Output::Error("HTML output, which katib cannot show".into()))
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

/// The code without `#|` option lines.
fn body(code: &str) -> String {
    code.lines()
        .filter(|l| !l.trim_start().starts_with("#|"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The names a setup cell binds, if it is one: `#| include: false`, and only imports. For R,
/// only `library(pkg)` lines, and the names are the packages.
fn setup_imports(lang: &str, code: &str) -> Option<Vec<String>> {
    let hidden = code.lines().any(|l| {
        l.trim_start()
            .strip_prefix("#|")
            .and_then(|o| o.split_once(':'))
            .is_some_and(|(k, v)| k.trim() == "include" && v.trim() == "false")
    });
    if !hidden {
        return None;
    }
    let mut names = Vec::new();
    for line in code.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if lang == "r" {
            names.push(r_library(line)?.to_owned());
            continue;
        }
        let bound: Vec<&str> = if let Some(rest) = line.strip_prefix("import ") {
            // `import a.b` binds `a`; `import a.b as c` binds `c`.
            rest.split(',')
                .map(|part| match part.split_once(" as ") {
                    Some((_, alias)) => alias.trim(),
                    None => part.trim().split('.').next().unwrap_or(""),
                })
                .collect()
        } else if let Some((_, names)) = line
            .strip_prefix("from ")
            .and_then(|rest| rest.split_once(" import "))
        {
            names
                .split(',')
                .map(|part| match part.split_once(" as ") {
                    Some((_, alias)) => alias.trim(),
                    None => part.trim(),
                })
                .collect()
        } else {
            return None;
        };
        for name in bound {
            if !is_ident(name) {
                return None;
            }
            names.push(name.to_owned());
        }
    }
    Some(names)
}

/// The package of a `library(pkg)` or `library("pkg")` line.
fn r_library(line: &str) -> Option<&str> {
    let mut p = Parser {
        s: line,
        at: 0,
        r: true,
    };
    (p.ident()? == "library" && p.eat('(')).then_some(())?;
    p.skip_space();
    let start = p.at;
    let package = match p.ident() {
        Some(name) => name,
        None => {
            p.literal()?;
            let quoted = &line[start..p.at];
            let name = quoted.get(1..quoted.len() - 1)?;
            is_r_ident(name).then_some(name)?
        }
    };
    p.eat(')').then_some(())?;
    p.skip_space();
    (p.at == line.len()).then_some(package)
}

/// An R name a query may use: a letter, then letters, digits, `.` or `_`. Not backquoted,
/// and not starting with `.`, which R uses for internals.
fn is_r_ident(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The name a query cell calls on, if `code` is exactly `name(args)` or
/// `name.method(args)` (`name$method(args)` in `r`) with literal arguments. No name may
/// start with `_` (or `.` in R), so a query cannot reach `__class__` and through it the
/// interpreter.
fn query_root(code: &str, r: bool) -> Option<&str> {
    let mut p = Parser { s: code, at: 0, r };
    let root = p.ident()?;
    if p.eat(if r { '$' } else { '.' }) {
        p.ident()?;
    }
    if !p.eat('(') {
        return None;
    }
    loop {
        if p.eat(')') {
            break;
        }
        let save = p.at;
        if !(p.ident().is_some() && p.eat('=')) {
            p.at = save;
        }
        p.literal()?;
        if !p.eat(',') {
            p.eat(')').then_some(())?;
            break;
        }
    }
    p.skip_space();
    (p.at == p.s.len()).then_some(root)
}

struct Parser<'a> {
    s: &'a str,
    at: usize,
    /// R's names and literals, not Python's.
    r: bool,
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.at..]
    }

    fn skip_space(&mut self) {
        let rest = self.rest();
        self.at += rest.len() - rest.trim_start().len();
    }

    fn eat(&mut self, c: char) -> bool {
        self.skip_space();
        let hit = self.rest().starts_with(c);
        if hit {
            self.at += c.len_utf8();
        }
        hit
    }

    fn ident(&mut self) -> Option<&'a str> {
        self.skip_space();
        let rest = self.rest();
        let len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || (self.r && c == '.')))
            .unwrap_or(rest.len());
        let name = &rest[..len];
        let ok = if self.r {
            is_r_ident(name)
        } else {
            is_ident(name) && !name.starts_with('_')
        };
        ok.then(|| {
            self.at += len;
            name
        })
    }

    fn keywords(&self) -> &'static [&'static str] {
        if self.r {
            &["TRUE", "FALSE", "NULL", "NA"]
        } else {
            &["True", "False", "None"]
        }
    }

    /// A number, a string without prefix, or a keyword: `True`, `False`, `None` in Python,
    /// `TRUE`, `FALSE`, `NULL`, `NA` in R.
    fn literal(&mut self) -> Option<()> {
        self.skip_space();
        let rest = self.rest();
        let len = if let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
            let mut escaped = false;
            let end = rest[1..].char_indices().find_map(|(i, c)| match c {
                '\n' => Some(None),
                _ if escaped => {
                    escaped = false;
                    None
                }
                '\\' => {
                    escaped = true;
                    None
                }
                _ if c == quote => Some(Some(i)),
                _ => None,
            })??;
            end + 2
        } else if let Some(word) = self.keywords().iter().find(|w| {
            rest.starts_with(**w)
                && !rest[w.len()..]
                    .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        }) {
            word.len()
        } else {
            let sign = usize::from(rest.starts_with('-'));
            let digits = rest[sign..]
                .find(|c: char| !(c.is_ascii_digit() || c == '.' || (!self.r && c == '_')))
                .unwrap_or(rest.len() - sign);
            let number = &rest[sign..sign + digits];
            if !number.starts_with(|c: char| c.is_ascii_digit()) || number.matches('.').count() > 1
            {
                return None;
            }
            // `2026L` is an R integer.
            sign + digits + usize::from(self.r && rest[sign + digits..].starts_with('L'))
        };
        self.at += len;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TempDir;

    const NOTE: &str = "# Board\n\n```{python}\n#| include: false\nfrom acme_reports import company\n```\n\nText.\n\n```{python}\ncompany.profitloss(year=2026)\n```\n\n```{python}\ncompany.profitloss(year=2026)\n```\n\n```python\nnot a cell\n```\n";

    #[test]
    fn languages_come_from_braces_only() {
        assert_eq!(cell_lang("{python}"), Some("python"));
        assert_eq!(cell_lang("{r"), Some("r"));
        assert_eq!(cell_lang("python"), None);
        assert_eq!(cell_lang("{}"), None);
    }

    #[test]
    fn cells_are_classified_and_counted() {
        let cells = note_cells(NOTE);
        let kinds: Vec<_> = cells.iter().map(|c| (c.kind, c.occurrence)).collect();
        assert_eq!(
            kinds,
            [
                (CellKind::Setup, 0),
                (CellKind::Query, 0),
                (CellKind::Query, 1)
            ]
        );
        assert_eq!(
            &NOTE[cells[1].range.clone()],
            "```{python}\ncompany.profitloss(year=2026)\n```"
        );
        assert!(auto_runs(&cells));
    }

    #[test]
    fn a_query_is_one_call_with_literal_arguments() {
        for ok in [
            "company.profitloss(year=2026)",
            "company.profitloss()",
            "f(1, -2.5, 'a)b', \"c\\\"d\", True, x=None,)",
            "  company.table(\n  year=2026,\n  unit=\"k\"\n)\n",
        ] {
            assert_eq!(query_root(ok, false).map(|_| ()), Some(()), "{ok}");
        }
        for bad in [
            "company.profitloss(year=y)",
            "company.profitloss(year=2026); other()",
            "company.a.b(1)",
            "company.__class__(1)",
            "_private(1)",
            "company.profitloss(f'{x}')",
            "company.profitloss(open('x'))",
            "company.profitloss(1",
            "company.profitloss",
            "company.profitloss(1..2)",
            "company.profitloss(Trueish)",
        ] {
            assert_eq!(query_root(bad, false), None, "{bad}");
        }
    }

    #[test]
    fn a_query_must_call_an_imported_name() {
        let text = "```{python}\n#| include: false\nimport acme_reports as ar\n```\n\n```{python}\nar.pl(1)\n```\n\n```{python}\nos.system('x')\n```\n";
        let kinds: Vec<_> = note_cells(text).iter().map(|c| c.kind).collect();
        assert_eq!(kinds, [CellKind::Setup, CellKind::Query, CellKind::Plain]);
        assert!(!auto_runs(&note_cells(text)));
    }

    #[test]
    fn a_setup_cell_is_hidden_and_holds_only_imports() {
        assert_eq!(
            setup_imports(
                "python",
                "#| include: false\nimport a.b, c as d\nfrom e import f, g as h\n# note\n"
            ),
            Some(vec!["a".into(), "d".into(), "f".into(), "h".into()])
        );
        assert_eq!(setup_imports("python", "import a\n"), None);
        assert_eq!(
            setup_imports("python", "#| include: false\nimport a\nx = 1\n"),
            None
        );
        assert_eq!(
            setup_imports("python", "#| include: false\nfrom a import *\n"),
            None
        );
    }

    #[test]
    fn r_cells_follow_their_own_rules() {
        let text = "```{r}\n#| include: false\nlibrary(acmereports)\nlibrary(\"tidy.data\")\n```\n\n```{r}\nprofitloss(year = 2026L, unit = \"m\", draft = FALSE)\n```\n\n```{r}\nreport$pl(NA)\n```\n\n```{r}\nx <- 1\n```\n";
        let cells = note_cells(text);
        let kinds: Vec<_> = cells.iter().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            [
                CellKind::Setup,
                CellKind::Query,
                CellKind::Query,
                CellKind::Plain
            ]
        );
        assert_eq!(
            setup_imports("r", &cells[0].code),
            Some(vec!["acmereports".into(), "tidy.data".into()])
        );
        assert!(!auto_runs(&cells));
        assert!(auto_runs(&cells[..3]));
        // Without a library() setup cell, an R call is not a query.
        assert_eq!(
            note_cells("```{r}\nprofitloss()\n```\n")[0].kind,
            CellKind::Plain
        );
        for bad in [
            "pkg::fn(1)",
            ".internal(1)",
            "f(x = y)",
            "f(Sys.time())",
            "f(1); g()",
            "`f`(1)",
            "f(TRUEx)",
            "f(1_000)",
            "a$.b(1)",
        ] {
            assert_eq!(query_root(bad, true), None, "{bad}");
        }
        for bad in [
            "library(a); system('x')",
            "library(.a)",
            "require(a)",
            "library(a, b)",
        ] {
            assert_eq!(r_library(bad), None, "{bad}");
        }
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
    fn r_and_plain_python_do_not_run_without_asking() {
        assert!(!auto_runs(&note_cells("```{r}\n1\n```\n")));
        assert!(!auto_runs(&note_cells("```{python}\nprint(1)\n```\n")));
        assert!(!auto_runs(&note_cells("text\n")));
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
                {"output_type": "display_data", "data": {"text/html": "<b>"}},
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
        assert!(matches!(&second[2], Output::Error(e) if e.contains("HTML")));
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
        assert!(check_url("ftp://x").is_err());
        assert!(check_url("https://").is_err());
    }
}
