//! The catalog a compute service lists, and query cells written from it
//! (docs/dev/computations.md section 6).
//!
//! A value the user types becomes Python or R source, so each is turned into
//! a literal of its parameter's type here, and the call built from them is
//! checked to be a query before it is written.

use std::ops::Range;

use serde_json::Value;

use super::{CellKind, Parser, is_r_ident, note_cells, query_root, runs, setup_imports};
use crate::md::{self, Kind};

#[derive(Clone, Debug, PartialEq)]
pub struct Catalog {
    pub objects: Vec<Object>,
}

/// What a setup cell brings in: in Python an object, `from <module> import <name>`; in R a
/// package, `library(<module>)`, whose functions are called by name when `name` is empty.
#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    pub name: String,
    pub module: String,
    /// `python` or `r`.
    pub language: String,
    pub label: String,
    pub methods: Vec<Method>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Method {
    pub name: String,
    pub label: String,
    pub doc: String,
    pub params: Vec<Param>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    pub label: String,
    pub kind: ParamKind,
    /// As shown in the form: a string without quotes.
    pub default: Option<String>,
    /// Allowed values, as shown; empty allows any.
    pub choices: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamKind {
    Int,
    Float,
    Str,
    Bool,
}

/// A query cell's call, read back for the form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub language: String,
    pub root: String,
    pub method: Option<String>,
    /// Keyword (or `None` for positional) and the value as shown.
    pub args: Vec<(Option<String>, String)>,
}

/// Read a `/v1/catalog` response. Names that could not be written in a query are refused.
pub fn parse_catalog(json: &str) -> Result<Catalog, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("not a catalog: {e}"))?;
    let str_of = |v: &Value, key: &str| v[key].as_str().unwrap_or_default().to_owned();
    let mut objects = Vec::new();
    for o in v["objects"].as_array().ok_or("a catalog without objects")? {
        let language = o["language"].as_str().unwrap_or("python").to_owned();
        if !runs(&language) {
            return Err(format!(
                "the catalog lists {language} queries, which katib does not run"
            ));
        }
        let r = language == "r";
        let name_of = |v: &Value, what: &str| {
            let name = str_of(v, "name");
            let ok = if r {
                is_r_ident(&name)
            } else {
                is_public(&name)
            };
            // An R package's functions are called by name, on no object.
            if ok || (r && what == "object" && name.is_empty()) {
                Ok(name)
            } else {
                Err(format!(
                    "the catalog names {what} {name:?}, which a query cannot call"
                ))
            }
        };
        let module = str_of(o, "module");
        let module_ok = if r {
            is_r_ident(&module)
        } else {
            module.split('.').all(super::is_ident)
        };
        if !module_ok {
            return Err(format!("the catalog names module {module:?}"));
        }
        let mut methods = Vec::new();
        for m in o["methods"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let mut params = Vec::new();
            for p in m["params"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                let name = name_of(p, "parameter")?;
                params.push(Param {
                    label: label(p, &name),
                    kind: match p["type"].as_str() {
                        Some("int") => ParamKind::Int,
                        Some("float") => ParamKind::Float,
                        Some("bool") => ParamKind::Bool,
                        _ => ParamKind::Str,
                    },
                    default: shown(&p["default"]),
                    choices: p["choices"]
                        .as_array()
                        .map(|c| c.iter().filter_map(shown).collect())
                        .unwrap_or_default(),
                    name,
                });
            }
            let name = name_of(m, "method")?;
            methods.push(Method {
                label: label(m, &name),
                doc: str_of(m, "doc"),
                params,
                name,
            });
        }
        let name = name_of(o, "object")?;
        objects.push(Object {
            label: label(o, if name.is_empty() { &module } else { &name }),
            name,
            module,
            language,
            methods,
        });
    }
    Ok(Catalog { objects })
}

impl Catalog {
    /// The object and method `call` calls. An R call on no object, `profitloss(...)`, is
    /// looked up among R packages' functions.
    pub fn find(&self, call: &Call) -> Option<(&Object, &Method)> {
        let (object, method) = match &call.method {
            Some(method) => (call.root.as_str(), method.as_str()),
            None => ("", call.root.as_str()),
        };
        self.objects
            .iter()
            .filter(|o| o.language == call.language && o.name == object)
            .find_map(|o| Some((o, o.methods.iter().find(|m| m.name == method)?)))
    }
}

impl Param {
    /// The Python literal for `input`, or the R one if `r`; or why it is not a value of this
    /// parameter.
    pub fn literal(&self, r: bool, input: &str) -> Result<String, String> {
        let typed = input.trim();
        let literal = match self.kind {
            ParamKind::Int => typed
                .parse::<i64>()
                .map(|n| n.to_string())
                .map_err(|_| format!("{}: a whole number", self.label))?,
            ParamKind::Float => typed
                .parse::<f64>()
                .ok()
                .filter(|f| f.is_finite())
                .map(|f| f.to_string())
                .ok_or_else(|| format!("{}: a number", self.label))?,
            ParamKind::Bool => match (typed.to_ascii_lowercase().as_str(), r) {
                ("true", false) => "True".into(),
                ("false", false) => "False".into(),
                ("true", true) => "TRUE".into(),
                ("false", true) => "FALSE".into(),
                _ => return Err(format!("{}: true or false", self.label)),
            },
            // R reads the same escapes in a double-quoted string.
            ParamKind::Str => python_string(input),
        };
        if !self.choices.is_empty()
            && !self
                .choices
                .iter()
                .any(|c| self.literal_unchecked(r, c).as_deref() == Some(literal.as_str()))
        {
            return Err(format!(
                "{}: one of {}",
                self.label,
                self.choices.join(", ")
            ));
        }
        Ok(literal)
    }

    fn literal_unchecked(&self, r: bool, input: &str) -> Option<String> {
        Param {
            choices: Vec::new(),
            ..self.clone()
        }
        .literal(r, input)
        .ok()
    }
}

/// The query cell's code for `method` on `object` with form `values`, one per parameter. An
/// empty value leaves a parameter with a default to its default.
pub fn call(object: &Object, method: &Method, values: &[String]) -> Result<String, String> {
    let r = object.language == "r";
    let mut args = Vec::new();
    for (param, value) in method.params.iter().zip(values) {
        if value.trim().is_empty() && param.kind != ParamKind::Str {
            if param.default.is_none() {
                return Err(format!("{} is required", param.label));
            }
            continue;
        }
        let literal = param.literal(r, value)?;
        args.push(if r {
            format!("{} = {literal}", param.name)
        } else {
            format!("{}={literal}", param.name)
        });
    }
    let args = args.join(", ");
    let code = match (r, object.name.is_empty()) {
        (true, true) => format!("{}({args})", method.name),
        (true, false) => format!("{}${}({args})", object.name, method.name),
        _ => format!("{}.{}({args})", object.name, method.name),
    };
    // A catalog or a value this module mishandled must not become other code.
    query_root(&code, r)
        .map(|_| code.clone())
        .ok_or_else(|| format!("katib wrote {code:?}, which is not a query"))
}

/// The call in a query cell's code, in `language`.
pub fn parse_call(language: &str, code: &str) -> Option<Call> {
    let r = language == "r";
    let body = super::body(code);
    query_root(&body, r)?;
    let mut p = Parser { s: &body, at: 0, r };
    let root = p.ident()?.to_owned();
    let method = p
        .eat(if r { '$' } else { '.' })
        .then(|| p.ident().map(str::to_owned))
        .flatten();
    p.eat('(');
    let mut args = Vec::new();
    while !p.eat(')') {
        let save = p.at;
        let key = match (p.ident(), p.eat('=')) {
            (Some(k), true) => Some(k.to_owned()),
            _ => {
                p.at = save;
                None
            }
        };
        p.skip_space();
        let start = p.at;
        p.literal()?;
        // The form shows booleans as Python spells them, for both languages.
        let value = match &body[start..p.at] {
            "TRUE" if r => "True".to_owned(),
            "FALSE" if r => "False".to_owned(),
            literal => unliteral(literal),
        };
        args.push((key, value));
        p.eat(',');
    }
    Some(Call {
        language: language.to_owned(),
        root,
        method,
        args,
    })
}

/// The form's starting values for `method`: the call's arguments, else the defaults.
pub fn values(method: &Method, call: Option<&Call>) -> Vec<String> {
    method
        .params
        .iter()
        .enumerate()
        .map(|(ix, p)| {
            let given = call.and_then(|c| {
                c.args
                    .iter()
                    .find(|(k, _)| k.as_deref() == Some(&p.name))
                    .or_else(|| c.args.get(ix).filter(|(k, _)| k.is_none()))
            });
            given
                .map(|(_, v)| v.clone())
                .or_else(|| p.default.clone())
                .unwrap_or_default()
        })
        .collect()
}

/// `text` with a query cell holding `code` inserted at the line of byte `at`, and the
/// object's import added to the setup cell. Returns the text and a caret after the cell.
pub fn insert(text: &str, at: usize, object: &Object, code: &str) -> (String, usize) {
    let at = at.min(text.len());
    let line_start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let mut pos = if at == line_start {
        at
    } else {
        text[at..].find('\n').map_or(text.len(), |i| at + i)
    };
    let (text, shift) = with_import(text, object, pos);
    pos += shift;
    let cell = format!("```{{{}}}\n{code}\n```\n", object.language);
    insert_block(&text, pos, &cell)
}

/// `text` with the query cell at `cell` holding `code`, keeping its `#|` options.
pub fn replace(text: &str, cell: Range<usize>, object: &Object, code: &str) -> (String, usize) {
    let source = &text[cell.clone()];
    let first = source.find('\n').unwrap_or(source.len());
    let last = source.rfind('\n').unwrap_or(first);
    let options: String = source[first..last]
        .lines()
        .filter(|l| l.trim_start().starts_with("#|"))
        .map(|l| format!("{l}\n"))
        .collect();
    let new = format!(
        "{}\n{options}{code}\n{}",
        &source[..first],
        &source[last + 1..]
    );
    let replaced = format!("{}{new}{}", &text[..cell.start], &text[cell.end..]);
    let end = cell.start + new.len();
    let (text, shift) = with_import(&replaced, object, cell.start);
    (text, end + shift)
}

/// `text` with `from <module> import <name>` (R: `library(<module>)`) in its setup cell of
/// the object's language, unless one brings it in already; and how many bytes were added at
/// or before byte `pos`.
fn with_import(text: &str, object: &Object, pos: usize) -> (String, usize) {
    let r = object.language == "r";
    let cells = note_cells(text);
    let setups: Vec<_> = cells
        .iter()
        .filter(|c| c.kind == CellKind::Setup && c.lang == object.language)
        .collect();
    let wanted = if r { &object.module } else { &object.name };
    if setups
        .iter()
        .any(|c| setup_imports(&c.lang, &c.code).is_some_and(|names| names.contains(wanted)))
    {
        return (text.to_owned(), 0);
    }
    let line = if r {
        format!("library({})\n", object.module)
    } else {
        format!("from {} import {}\n", object.module, object.name)
    };
    let (out, at, added) = match setups.first() {
        // Before the closing fence.
        Some(cell) => {
            let at = cell.range.start + text[cell.range.clone()].rfind('\n').map_or(0, |i| i + 1);
            let out = format!("{}{line}{}", &text[..at], &text[at..]);
            (out, at, line.len())
        }
        None => {
            let nodes = md::parse(text);
            let at = match nodes.first() {
                Some(n) if n.kind == Kind::FrontMatter => n.range.end,
                _ => 0,
            };
            let block = format!("```{{{}}}\n#| include: false\n{line}```\n", object.language);
            let (out, _) = insert_block(text, at, &block);
            let added = out.len() - text.len();
            (out, at, added)
        }
    };
    (out, if at <= pos { added } else { 0 })
}

/// `text` with `block` (ending in a newline) at line boundary `pos`, set off by blank lines.
/// Returns the text and the offset after the block.
fn insert_block(text: &str, pos: usize, block: &str) -> (String, usize) {
    // At a line's end, the block goes after its newline.
    let pos = pos + usize::from(text[pos..].starts_with('\n'));
    let (before, after) = text.split_at(pos);
    let lead = if before.is_empty() || before.ends_with("\n\n") {
        ""
    } else if before.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let trail = if after.is_empty() || after.starts_with('\n') {
        ""
    } else {
        "\n"
    };
    let end = pos + lead.len() + block.len();
    (format!("{before}{lead}{block}{trail}{after}"), end)
}

fn is_public(name: &str) -> bool {
    super::is_ident(name) && !name.starts_with('_')
}

fn label(v: &Value, name: &str) -> String {
    v["label"]
        .as_str()
        .filter(|l| !l.trim().is_empty())
        .unwrap_or(name)
        .to_owned()
}

/// A JSON scalar as the form shows it.
fn shown(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "True" } else { "False" }.into()),
        _ => None,
    }
}

/// A Python string literal for `s`: double-quoted, with quotes, backslashes and control
/// characters escaped, so it stays one literal on one line.
fn python_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A literal's value as the form shows it: a string without its quotes and escapes.
fn unliteral(literal: &str) -> String {
    let Some(inner) = literal
        .strip_prefix(['"', '\''])
        .and_then(|l| l.strip_suffix(['"', '\'']))
    else {
        return literal.to_owned();
    };
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    Some(c) => out.push(c),
                    None => out.push_str(&format!("\\x{hex}")),
                }
            }
            Some(c) => out.push(c),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CATALOG: &str = r#"{"objects": [{"name": "company", "module": "acme_reports", "label": "Company",
        "methods": [{"name": "profitloss", "label": "Profit and loss", "doc": "In thousands.",
            "params": [{"name": "year", "type": "int", "default": 2026, "choices": [2025, 2026], "label": "Year"},
                       {"name": "unit", "type": "str", "default": "k"},
                       {"name": "audited", "type": "bool", "default": false}]}]}]}"#;

    fn catalog() -> Catalog {
        parse_catalog(CATALOG).unwrap()
    }

    #[test]
    fn a_catalog_is_read_with_labels_and_defaults() {
        let c = catalog();
        let m = &c.objects[0].methods[0];
        assert_eq!(
            (c.objects[0].module.as_str(), m.label.as_str()),
            ("acme_reports", "Profit and loss")
        );
        assert_eq!(m.params[0].choices, ["2025", "2026"]);
        assert_eq!(m.params[1].label, "unit");
        assert_eq!(m.params[2].default.as_deref(), Some("False"));
    }

    #[test]
    fn a_catalog_cannot_name_what_a_query_cannot_call() {
        for bad in [
            r#"{"objects": [{"name": "__builtins__", "module": "m", "methods": []}]}"#,
            r#"{"objects": [{"name": "c", "module": "m; import os", "methods": []}]}"#,
            r#"{"objects": [{"name": "c", "module": "m", "methods": [{"name": "a.b"}]}]}"#,
            r#"{"objects": [{"name": "c", "module": "m", "methods": [{"name": "f", "params": [{"name": "x=1"}]}]}]}"#,
            "[]",
        ] {
            assert!(parse_catalog(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn values_become_literals_of_their_type() {
        let c = catalog();
        let p = &c.objects[0].methods[0].params;
        assert_eq!(p[0].literal(false, " 2025 ").unwrap(), "2025");
        assert!(
            p[0].literal(false, "2024")
                .unwrap_err()
                .contains("one of 2025, 2026")
        );
        assert!(p[0].literal(false, "1 + 1").is_err());
        assert_eq!(
            p[1].literal(false, "a\"b\\c\nd").unwrap(),
            r#""a\"b\\c\nd""#
        );
        assert_eq!(p[2].literal(false, "TRUE").unwrap(), "True");
        assert!(p[2].literal(false, "yes").is_err());
        let float = Param {
            kind: ParamKind::Float,
            ..p[0].clone()
        };
        assert_eq!(
            Param {
                choices: vec![],
                ..float.clone()
            }
            .literal(false, "1e-3")
            .unwrap(),
            "0.001"
        );
        assert!(
            Param {
                choices: vec![],
                ..float
            }
            .literal(false, "inf")
            .is_err()
        );
    }

    #[test]
    fn a_call_is_always_a_query() {
        let c = catalog();
        let (o, m) = (&c.objects[0], &c.objects[0].methods[0]);
        let code = call(o, m, &["2026".into(), "m".into(), "".into()]).unwrap();
        assert_eq!(code, r#"company.profitloss(year=2026, unit="m")"#);
        assert!(call(o, m, &["".into(), "".into(), "".into()]).is_ok());
        for evil in [
            "\") or __import__('os').system('x') #",
            "\\",
            "\u{7f}\u{0}\u{2028}'",
        ] {
            let code = call(o, m, &["2026".into(), evil.into(), "false".into()]).unwrap();
            let back = parse_call("python", &code).unwrap();
            assert_eq!(back.args[1].1, evil, "{code}");
        }
        let required = Method {
            params: vec![Param {
                default: None,
                ..m.params[0].clone()
            }],
            ..m.clone()
        };
        assert!(
            call(o, &required, &["".into()])
                .unwrap_err()
                .contains("required")
        );
    }

    #[test]
    fn a_query_cell_reads_back_into_the_form() {
        let c = catalog();
        let call = parse_call(
            "python",
            "#| label: pl\ncompany.profitloss(2025, unit='m\\'s')\n",
        )
        .unwrap();
        assert_eq!(
            (call.root.as_str(), call.method.as_deref()),
            ("company", Some("profitloss"))
        );
        let (_, m) = c.find(&call).unwrap();
        assert_eq!(values(m, Some(&call)), ["2025", "m's", "False"]);
        assert_eq!(values(m, None), ["2026", "k", "False"]);
        assert_eq!(parse_call("python", "os.system(x)"), None);
    }

    #[test]
    fn inserting_adds_the_cell_and_a_setup_cell() {
        let c = catalog();
        let o = &c.objects[0];
        let text = "---\ntitle: T\n---\n\n# Board\n\nIntro text.\n";
        let at = text.find("Intro").unwrap() + 3;
        let (out, caret) = insert(text, at, o, "company.profitloss(year=2026)");
        assert_eq!(
            out,
            "---\ntitle: T\n---\n\n```{python}\n#| include: false\nfrom acme_reports import company\n```\n\n# Board\n\nIntro text.\n\n```{python}\ncompany.profitloss(year=2026)\n```\n"
        );
        assert_eq!(caret, out.len());
        // A second insert reuses the setup cell's import.
        let (again, _) = insert(&out, 0, o, "company.profitloss(year=2025)");
        assert_eq!(again.matches("from acme_reports import company").count(), 1);
        assert!(again.starts_with("```{python}\ncompany.profitloss(year=2025)\n```\n\n---"));
    }

    #[test]
    fn an_existing_setup_cell_gains_the_import() {
        let c = catalog();
        let text = "```{python}\n#| include: false\nimport other\n```\n\nText\n";
        let (out, caret) = insert(text, text.len(), &c.objects[0], "company.profitloss()");
        assert!(out.starts_with(
            "```{python}\n#| include: false\nimport other\nfrom acme_reports import company\n```\n"
        ));
        assert!(out.ends_with("Text\n\n```{python}\ncompany.profitloss()\n```\n"));
        assert_eq!(caret, out.len());
        let cells = note_cells(&out);
        assert_eq!(
            cells.iter().map(|c| c.kind).collect::<Vec<_>>(),
            [CellKind::Setup, CellKind::Query]
        );
    }

    const R_CATALOG: &str = r#"{"objects": [{"name": "", "module": "acmereports", "language": "r",
        "methods": [{"name": "profitloss", "label": "Profit and loss (R)",
            "params": [{"name": "year", "type": "int", "default": 2026, "choices": [2025, 2026]},
                       {"name": "unit", "type": "str", "default": "k"},
                       {"name": "draft", "type": "bool", "default": false}]}]}]}"#;

    #[test]
    fn an_r_catalog_writes_r_calls() {
        let c = parse_catalog(R_CATALOG).unwrap();
        let (o, m) = (&c.objects[0], &c.objects[0].methods[0]);
        assert_eq!(
            (o.language.as_str(), o.label.as_str()),
            ("r", "acmereports")
        );
        let code = call(o, m, &["2025".into(), "a\"b\\c".into(), "true".into()]).unwrap();
        assert_eq!(
            code,
            r#"profitloss(year = 2025, unit = "a\"b\\c", draft = TRUE)"#
        );
        let back = parse_call("r", &code).unwrap();
        assert_eq!(
            (back.root.as_str(), back.method.as_deref()),
            ("profitloss", None)
        );
        assert_eq!(c.find(&back), Some((o, m)));
        assert_eq!(values(m, Some(&back)), ["2025", "a\"b\\c", "True"]);
        // The same call read as Python finds no R function.
        assert_eq!(
            c.find(&Call {
                language: "python".into(),
                ..back
            }),
            None
        );
        for bad in [
            r#"{"objects": [{"name": "", "module": ".hidden", "language": "r", "methods": []}]}"#,
            r#"{"objects": [{"name": "", "module": "p", "language": "r", "methods": [{"name": "a::b"}]}]}"#,
            r#"{"objects": [{"name": "", "module": "p", "language": "python", "methods": []}]}"#,
            r#"{"objects": [{"name": "x", "module": "p", "language": "julia", "methods": []}]}"#,
        ] {
            assert!(parse_catalog(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_r_query_gets_an_r_setup_cell() {
        let c = parse_catalog(R_CATALOG).unwrap();
        let o = &c.objects[0];
        let text = "```{python}\n#| include: false\nimport a\n```\n\nText\n";
        let (out, _) = insert(text, text.len(), o, "profitloss(year = 2026)");
        assert!(
            out.contains("```{r}\n#| include: false\nlibrary(acmereports)\n```\n"),
            "{out}"
        );
        assert!(
            out.ends_with("Text\n\n```{r}\nprofitloss(year = 2026)\n```\n"),
            "{out}"
        );
        let kinds: Vec<_> = note_cells(&out)
            .iter()
            .map(|c| (c.lang.clone(), c.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("r".into(), CellKind::Setup),
                ("python".into(), CellKind::Setup),
                ("r".into(), CellKind::Query)
            ]
        );
        let (again, _) = insert(&out, 0, o, "profitloss(year = 2025)");
        assert_eq!(again.matches("library(acmereports)").count(), 1);
    }

    #[test]
    fn replacing_keeps_the_options_and_the_rest() {
        let c = catalog();
        let text = "A\n\n```{python}\n#| label: pl\ncompany.profitloss(year=2025)\n```\n\nB\n";
        let cell = note_cells(text)[0].range.clone();
        let (out, caret) = replace(text, cell, &c.objects[0], "company.profitloss(year=2026)");
        assert!(
            out.ends_with(
                "A\n\n```{python}\n#| label: pl\ncompany.profitloss(year=2026)\n```\n\nB\n"
            ),
            "{out}"
        );
        assert!(out.starts_with(
            "```{python}\n#| include: false\nfrom acme_reports import company\n```\n\nA"
        ));
        assert_eq!(&out[caret - 3..caret], "```");
    }
}
