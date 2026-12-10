//! A `q2 lsp` client: q2's diagnostics for notes as they are typed, unsaved text
//! included (docs/dev/q2-integration.md, `q2-proc` variant).
//!
//! `q2 lsp` gives positions in characters (Unicode scalar values), not the UTF-16 units
//! the protocol defaults to, and negotiates no other. It exits when its stdin closes.
//! Messages go to it from a thread of their own: a q2 that stops reading must not block
//! the editor once the pipe is full.

use std::{
    io::{self, BufRead, BufReader, Write as _},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
};

use serde_json::{Value, json};

use crate::{export::find_program, md};

/// What q2 reports for raw HTML, which it renders as written: not marked.
const UNMARKED: [&str; 1] = ["Q-2-9"];

/// One diagnostic, at 0-based lines and character columns.
#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub start: (usize, usize),
    pub end: (usize, usize),
    pub error: bool,
    pub code: Option<String>,
    pub message: String,
}

/// The diagnostics q2 published for the note at `path`, at `version` of its text.
#[derive(Clone, Debug, PartialEq)]
pub struct Published {
    pub path: PathBuf,
    pub version: Option<i64>,
    pub diagnostics: Vec<Diagnostic>,
}

/// A running `q2 lsp`. Dropping it stops q2.
pub struct Lsp {
    child: Child,
    /// To the thread that writes to q2.
    to_q2: mpsc::Sender<String>,
}

impl Lsp {
    /// Start `q2 lsp`; `on_publish` runs on a thread of its own for each publication.
    pub fn start(on_publish: impl FnMut(Published) + Send + 'static) -> Result<Self, String> {
        let q2 = find_program("q2").ok_or("q2 was not found")?;
        let mut child = Command::new(q2)
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start q2 lsp: {e}"))?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return Err("q2 lsp has no pipes".into());
        };
        let mut on_publish = on_publish;
        std::thread::spawn(move || {
            let mut out = BufReader::new(stdout);
            while let Some(message) = read_message(&mut out) {
                if message["method"] == "textDocument/publishDiagnostics"
                    && let Some(p) = published(&message["params"])
                {
                    on_publish(p);
                }
            }
        });
        let (to_q2, messages) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            for body in messages {
                let sent = write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len())
                    .and_then(|()| stdin.flush());
                if sent.is_err() {
                    break;
                }
            }
        });
        let mut lsp = Self { child, to_q2 };
        // q2 reads these in order, so the documents need not wait for its answer.
        lsp.send(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"processId": std::process::id(), "rootUri": null, "capabilities": {}},
        }))
        .and_then(|()| lsp.notify("initialized", json!({})))
        .map_err(|e| format!("q2 lsp: {e}"))?;
        Ok(lsp)
    }

    /// Start reading note `path`, holding `text`.
    pub fn open(&mut self, path: &Path, version: i64, text: &str) -> io::Result<()> {
        let uri = uri(path)?;
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": uri, "languageId": "quarto", "version": version, "text": text}}),
        )
    }

    /// Note `path` now holds `text`.
    pub fn change(&mut self, path: &Path, version: i64, text: &str) -> io::Result<()> {
        let uri = uri(path)?;
        self.notify(
            "textDocument/didChange",
            json!({"textDocument": {"uri": uri, "version": version}, "contentChanges": [{"text": text}]}),
        )
    }

    /// Stop reading note `path`.
    pub fn close(&mut self, path: &Path) -> io::Result<()> {
        let uri = uri(path)?;
        self.notify(
            "textDocument/didClose",
            json!({"textDocument": {"uri": uri}}),
        )
    }

    /// Whether q2 is still running.
    pub fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn notify(&mut self, method: &str, params: Value) -> io::Result<()> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    fn send(&mut self, message: &Value) -> io::Result<()> {
        self.to_q2
            .send(message.to_string())
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))
    }
}

impl Drop for Lsp {
    fn drop(&mut self) {
        // q2 exits when its stdin closes; the kill is for one that does not.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn uri(path: &Path) -> io::Result<String> {
    let path = std::path::absolute(path)?;
    url::Url::from_file_path(&path)
        .map(String::from)
        .map_err(|()| io::Error::other(format!("{} has no file URI", path.display())))
}

/// The next message from `out`, or `None` at its end.
fn read_message(out: &mut impl BufRead) -> Option<Value> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if out.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            len = value.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; len?];
    out.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn published(params: &Value) -> Option<Published> {
    let path = url::Url::parse(params["uri"].as_str()?)
        .ok()?
        .to_file_path()
        .ok()?;
    let place = |p: &Value| {
        Some((
            p["line"].as_u64()? as usize,
            p["character"].as_u64()? as usize,
        ))
    };
    let diagnostics = params["diagnostics"]
        .as_array()?
        .iter()
        .filter_map(|d| {
            Some(Diagnostic {
                start: place(&d["range"]["start"])?,
                end: place(&d["range"]["end"])?,
                // 1 is an error; a missing severity is the client's to choose.
                error: d["severity"].as_u64().is_none_or(|s| s == 1),
                code: d["code"].as_str().map(str::to_owned),
                message: d["message"].as_str().unwrap_or("").to_owned(),
            })
        })
        .collect();
    Some(Published {
        path,
        version: params["version"].as_i64(),
        diagnostics,
    })
}

/// `diagnostics` of `text` as marks with byte ranges, each once, with a fix where one is
/// known. Raw HTML (`UNMARKED`) and positions outside `text` are skipped.
pub fn issues(text: &str, diagnostics: &[Diagnostic]) -> Vec<md::Issue> {
    let lines: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let offset = |(line, column): (usize, usize)| {
        let start = *lines.get(line)?;
        let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
        let rest = &text[start..end];
        // The line's end when the column is just past its last character.
        Some(
            start
                + rest
                    .char_indices()
                    .nth(column)
                    .map_or(rest.len(), |(i, _)| i),
        )
    };
    let mut out: Vec<md::Issue> = Vec::new();
    for d in diagnostics {
        if d.code.as_deref().is_some_and(|c| UNMARKED.contains(&c)) {
            continue;
        }
        let (Some(start), Some(end)) = (offset(d.start), offset(d.end)) else {
            continue;
        };
        // An empty range marks the character there.
        let end = match end.max(start) {
            e if e > start => e,
            _ => text[start..]
                .chars()
                .next()
                .map_or(start, |c| start + c.len_utf8()),
        };
        let title = d.message.lines().next().unwrap_or("").trim();
        let message = match &d.code {
            Some(code) => format!("{title} ({code})"),
            None => title.to_owned(),
        };
        let issue = md::Issue {
            range: start..end,
            error: d.error,
            message,
            fix: md::q2_fix(text, start, d.code.as_deref()),
        };
        if !out.contains(&issue) {
            out.push(issue);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    fn d(
        start: (usize, usize),
        end: (usize, usize),
        code: Option<&str>,
        error: bool,
    ) -> Diagnostic {
        Diagnostic {
            start,
            end,
            error,
            code: code.map(str::to_owned),
            message: "Title: what is wrong\n  * a hint".into(),
        }
    }

    #[test]
    fn diagnostics_become_marks_by_character_column_once_each() {
        // q2 points after the quote, at its 6th character, which is byte 10.
        let text = "\u{1f600}\u{1f600} 5\" x\n<b>y</b>\n\nTerm\n: def\n";
        let quote = d((0, 5), (0, 6), Some("Q-2-11"), true);
        let issues = issues(
            text,
            &[
                quote.clone(),
                quote,
                d((1, 0), (1, 3), Some("Q-2-9"), false),
                d((4, 0), (4, 0), Some("Q-2-54"), false),
                d((9, 0), (9, 1), None, true),
            ],
        );
        let shown: Vec<_> = issues
            .iter()
            .map(|i| {
                (
                    &text[i.range.clone()],
                    i.error,
                    i.message.as_str(),
                    i.fix.is_some(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                (" ", true, "Title: what is wrong (Q-2-11)", false),
                // An empty range marks the character there.
                (":", false, "Title: what is wrong (Q-2-54)", true),
            ]
        );
    }

    #[test]
    fn messages_are_read_from_their_frames() {
        let body = r#"{"method":"textDocument/publishDiagnostics","params":{"uri":"file:///v/a%20b.md","version":4,"diagnostics":[{"range":{"start":{"line":1,"character":2},"end":{"line":1,"character":3}},"severity":2,"code":"Q-2-54","message":"m"}]}}"#;
        let stream = format!(
            "Content-Length: {}\r\n\r\n{body}content-length: 2\r\n\r\n{{}}",
            body.len()
        );
        let mut r = std::io::Cursor::new(stream);
        let m = read_message(&mut r).unwrap();
        assert_eq!(
            published(&m["params"]),
            Some(Published {
                path: "/v/a b.md".into(),
                version: Some(4),
                diagnostics: vec![Diagnostic {
                    start: (1, 2),
                    end: (1, 3),
                    error: false,
                    code: Some("Q-2-54".into()),
                    message: "m".into(),
                }],
            })
        );
        assert_eq!(read_message(&mut r), Some(json!({})));
        assert_eq!(read_message(&mut r), None);
    }

    /// Runs only where q2 is installed.
    #[test]
    fn q2_reports_the_text_it_was_sent_by_version() {
        if find_program("q2").is_none() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let mut lsp = Lsp::start(move |p| {
            let _ = tx.send(p);
        })
        .unwrap();
        let path = std::env::temp_dir().join("katib-q2-lsp-test/n.md");
        lsp.open(&path, 1, "# A\n\nB **bold\n").unwrap();
        let wait = || rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let p = wait();
        assert_eq!((p.path.clone(), p.version), (path.clone(), Some(1)));
        assert_eq!(p.diagnostics[0].code.as_deref(), Some("Q-2-13"));
        // Unsaved text: nothing on disk.
        lsp.change(&path, 2, "# A\n\nB **bold**\n").unwrap();
        let p = wait();
        assert_eq!((p.version, p.diagnostics.len()), (Some(2), 0));
        lsp.close(&path).unwrap();
        assert!(lsp.running());
        let mut child_gone = lsp;
        let _ = child_gone.child.kill();
        let _ = child_gone.child.wait();
        assert!(!child_gone.running());
    }
}
