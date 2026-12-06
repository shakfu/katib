//! The compute service client (docs/dev/computations.md section 4).
//!
//! With `KATIB_COMPUTE=dev`, cells run on this machine's interpreters: katib
//! starts `compute-stub/stub.py --dev` on first use, talks to it as to any
//! service, and stops it on quit. Per machine only, since dev mode runs any
//! cell a note holds.

use std::{
    fs,
    io::{BufRead as _, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::Mutex,
    time::Duration,
};

/// How long one run may take: its code can be slow.
const TIMEOUT: Duration = Duration::from_secs(120);

/// Where a vault's cells run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Service {
    /// The vault's `[compute] url`.
    Url(String),
    /// The stub katib starts on this machine.
    Dev,
}

impl Service {
    /// The service for a vault naming `url`: the dev stub when `KATIB_COMPUTE=dev` is set.
    pub fn for_vault(url: Option<String>) -> Option<Self> {
        Self::choose(
            url,
            std::env::var("KATIB_COMPUTE").is_ok_and(|v| v == "dev"),
        )
    }

    fn choose(url: Option<String>, dev: bool) -> Option<Self> {
        if dev {
            Some(Self::Dev)
        } else {
            url.map(Self::Url)
        }
    }

    pub fn is_dev(&self) -> bool {
        *self == Self::Dev
    }

    /// The base URL and access token. Starts the dev stub on first use, so call it off the
    /// UI thread.
    pub fn endpoint(&self) -> Result<(String, Option<String>), String> {
        match self {
            Self::Url(url) => Ok((url.clone(), token(url)?)),
            Self::Dev => dev_url().map(|url| (url, None)),
        }
    }
}

/// A running dev stub. Its standard input stays open while katib runs; the stub exits when
/// it closes, so it does not outlive a katib that crashed.
struct DevStub {
    child: Child,
    url: String,
}

static DEV: Mutex<Option<DevStub>> = Mutex::new(None);

/// The dev stub's URL, starting it, or starting it again if it exited.
fn dev_url() -> Result<String, String> {
    let mut dev = DEV.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(stub) = dev.as_mut()
        && matches!(stub.child.try_wait(), Ok(None))
    {
        return Ok(stub.url.clone());
    }
    let python = std::env::var("KATIB_PYTHON")
        .unwrap_or_else(|_| if cfg!(windows) { "python" } else { "python3" }.into());
    let script = std::env::var_os("KATIB_COMPUTE_STUB").map_or_else(
        || {
            PathBuf::from(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../compute-stub/stub.py"
            ))
        },
        PathBuf::from,
    );
    let args = std::env::var("KATIB_COMPUTE_ARGS").unwrap_or_default();
    let stub = start_stub(&python, &script, args.split_whitespace())?;
    let url = stub.url.clone();
    *dev = Some(stub);
    Ok(url)
}

/// Start `script` with `python` in dev mode on a free port, with `args` after.
fn start_stub<'a>(
    python: &str,
    script: &std::path::Path,
    args: impl Iterator<Item = &'a str>,
) -> Result<DevStub, String> {
    let mut child = Command::new(python)
        .arg("-B")
        .arg(script)
        .args(["--dev", "--port", "0"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("dev mode: cannot start {python} {}: {e}", script.display()))?;
    let mut line = String::new();
    let mut out = child.stdout.take().map(BufReader::new);
    let read = out.as_mut().map(|out| out.read_line(&mut line));
    // Anything else the stub or its interpreters print goes to katib's terminal; a closed
    // pipe would fail their next write.
    if let Some(out) = out {
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                eprintln!("{line}");
            }
        });
    }
    match line.trim().strip_prefix("KATIB_COMPUTE_URL=") {
        Some(url) if matches!(read, Some(Ok(_))) => Ok(DevStub {
            url: url.to_owned(),
            child,
        }),
        _ => {
            let _ = child.kill();
            let status = child.wait().map(|s| s.to_string()).unwrap_or_default();
            Err(format!(
                "dev mode: {} did not start ({status}); its errors are on katib's terminal",
                script.display()
            ))
        }
    }
}

/// Stop the dev stub, if katib started one.
pub fn stop_dev() {
    let stub = DEV.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(mut stub) = stub {
        drop(stub.child.stdin.take());
        let _ = stub.child.kill();
        let _ = stub.child.wait();
    }
}

/// Run `ipynb` on the service at `url`; the response ipynb. Blocks on the network, on a
/// runtime of its own, so call it off the UI thread.
pub fn run(url: &str, token: Option<&str>, ipynb: String) -> Result<String, String> {
    text(request(
        url,
        "/v1/run",
        token,
        Some((ipynb, "application/x-ipynb+json")),
    )?)
}

/// Render a bundle from `katib_core::export::bundle`; the rendered file. Blocks, as `run`
/// does.
pub fn render(url: &str, token: Option<&str>, bundle: String) -> Result<Vec<u8>, String> {
    request(url, "/v1/render", token, Some((bundle, "application/json")))
}

fn text(body: Vec<u8>) -> Result<String, String> {
    String::from_utf8(body).map_err(|_| "the compute service sent text that is not UTF-8".into())
}

/// GET `path`, or POST a body of a content type to it; the response body if it succeeded.
fn request(
    url: &str,
    path: &str,
    token: Option<&str>,
    body: Option<(String, &str)>,
) -> Result<Vec<u8>, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let client = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| e.to_string())?;
        let target = format!("{url}{path}");
        let mut request = match body {
            Some((body, kind)) => client.post(target).header("content-type", kind).body(body),
            None => client.get(target),
        };
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.map_err(|e| format!("{url}: {e}"))?;
        let status = response.status();
        let body = response.bytes().await.map_err(|e| format!("{url}: {e}"))?;
        if status.is_success() {
            Ok(body.to_vec())
        } else {
            let detail: String = String::from_utf8_lossy(&body)
                .trim()
                .chars()
                .take(600)
                .collect();
            Err(format!("{url}: {status}: {detail}"))
        }
    })
}

/// This machine's access token for the service at `url`, from `compute.key` in its config
/// folder. Never in the vault: a token must not be committed, and the vault must not choose
/// where it goes.
pub fn token(url: &str) -> Result<Option<String>, String> {
    let Some(dir) = katib_agent::machine::config_dir() else {
        return Ok(None);
    };
    match fs::read_to_string(dir.join("compute.key")) {
        Ok(keys) => token_for(&keys, url),
        Err(_) => Ok(None),
    }
}

/// The token `keys` binds to `url`'s origin (scheme, host and port). Each line of `keys` is
/// `<service url> <token>`; blank lines and `#` comments are skipped.
fn token_for(keys: &str, url: &str) -> Result<Option<String>, String> {
    let origin = |u: &str| reqwest::Url::parse(u).map(|u| u.origin());
    let want = origin(url).map_err(|e| format!("compute url {url}: {e}"))?;
    for line in keys.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((service, token)) = line.split_once(char::is_whitespace) else {
            return Err(
                "compute.key: write each token as `<service url> <token>`, so it \
                        goes only to that service"
                    .into(),
            );
        };
        match origin(service) {
            Ok(o) if o == want => return Ok(Some(token.trim().to_owned())),
            Ok(_) => {}
            Err(e) => return Err(format!("compute.key: {service}: {e}")),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufReader, Read as _, Write as _},
        net::TcpListener,
        thread,
    };

    /// Serve one request with `status` and `body`; return the server's URL and a handle
    /// yielding the request line, headers and body.
    fn serve_once(
        status: &'static str,
        body: &'static str,
    ) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let mut sent = vec![0; length];
            reader.read_exact(&mut sent).unwrap();
            let mut stream = stream;
            write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            head + &String::from_utf8(sent).unwrap()
        });
        (url, handle)
    }

    #[test]
    fn a_run_posts_the_notebook_with_the_token() {
        let (url, server) = serve_once("200 OK", "{\"cells\": []}");
        let out = run(&url, Some("t0k"), "{\"nb\": 1}".into()).unwrap();
        assert_eq!(out, "{\"cells\": []}");
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /v1/run HTTP/1.1"), "{request}");
        assert!(request.contains("authorization: Bearer t0k"), "{request}");
        assert!(request.ends_with("{\"nb\": 1}"));
    }

    #[test]
    fn a_refusal_reports_its_status_and_reason() {
        let (url, server) = serve_once("403 Forbidden", "module os is not allowed\n");
        let err = run(&url, None, "{}".into()).unwrap_err();
        assert!(
            err.contains("403") && err.contains("module os is not allowed"),
            "{err}"
        );
        assert!(!server.join().unwrap().contains("authorization"));
    }

    /// The client against `compute-stub/stub.py`, when Python 3 is installed.
    #[test]
    fn the_stub_runs_a_note_and_refuses_other_code() {
        let Some(stub) = Stub::start() else {
            return eprintln!("python3 not found; skipped");
        };
        let url = stub.url.clone();
        let note = "```{python}\n#| include: false\nfrom acme_reports import company\n```\n\n```{python}\ncompany.profitloss(year=2026)\n```\n";
        let cells = katib_core::compute::note_cells(note);
        let ipynb = run(&url, None, katib_core::compute::notebook(&cells)).unwrap();
        let dir = crate::test_dir("stub");
        std::fs::create_dir_all(&dir).unwrap();
        let vault = katib_core::Vault::open(&dir).unwrap();
        let record = katib_core::compute::read_record(&vault, &ipynb).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let outputs = record.outputs(&cells[1].code, 0).unwrap();
        assert!(
            matches!(&outputs[0], katib_core::compute::Output::Markdown(m) if m.contains("Operating profit")),
            "{outputs:?}"
        );
        // Catalog-only: a note chooses arguments to catalog methods, nothing more.
        let setup = "```{python}\n#| include: false\nfrom acme_reports import company\n```\n\n";
        for (cells, why) in [
            (
                "```{python}\nimport os\n```\n".to_owned(),
                "only catalog imports",
            ),
            (
                "```{python}\nfrom acme_reports import Table\n```\n".to_owned(),
                "acme_reports.Table is not in the catalog",
            ),
            (
                format!("{setup}```{{python}}\ncompany.__init__()\n```\n"),
                "not in the catalog",
            ),
            (
                format!("{setup}```{{python}}\ncompany.profitloss(year=1999)\n```\n"),
                "year must be one of 2025, 2026",
            ),
            (
                format!("{setup}```{{python}}\ncompany.profitloss(yr=2026)\n```\n"),
                "no parameter yr",
            ),
            (
                format!("{setup}```{{python}}\ncompany.profitloss(year=\"2026\")\n```\n"),
                "year must be of type int",
            ),
            (
                format!("{setup}```{{python}}\ncompany.profitloss(2026, year=2026)\n```\n"),
                "given twice",
            ),
            (
                format!("{setup}```{{python}}\ncompany.profitloss(2026, \"k\", 3)\n```\n"),
                "no parameter 3",
            ),
        ] {
            let notebook = katib_core::compute::notebook(&katib_core::compute::note_cells(&cells));
            let err = run(&url, None, notebook).unwrap_err();
            assert!(err.contains("403") && err.contains(why), "{cells}: {err}");
        }
    }

    /// `compute-stub/stub.py` on a free port, stopped on drop; or the service at
    /// `KATIB_TEST_COMPUTE_URL`, such as the container image.
    struct Stub {
        url: String,
        child: Option<std::process::Child>,
    }

    impl Stub {
        fn start() -> Option<Self> {
            if let Ok(url) = std::env::var("KATIB_TEST_COMPUTE_URL") {
                return Some(Self { url, child: None });
            }
            let port = TcpListener::bind("127.0.0.1:0")
                .ok()?
                .local_addr()
                .ok()?
                .port();
            let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../compute-stub/stub.py");
            let child = std::process::Command::new("python3")
                .args(["-B", script, "--port", &port.to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .ok()?;
            for _ in 0..100 {
                if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            Some(Self {
                url: format!("http://127.0.0.1:{port}"),
                child: Some(child),
            })
        }
    }

    impl Drop for Stub {
        fn drop(&mut self) {
            if let Some(child) = &mut self.child {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    /// An export rendered by the stub's Quarto, as when this machine has none.
    #[test]
    fn the_stub_renders_a_staged_note_and_refuses_paths_outside_it() {
        use katib_core::export::{self, Format};
        if export::find_quarto().is_none() {
            return eprintln!("quarto not found; skipped");
        }
        let Some(stub) = Stub::start() else {
            return eprintln!("python3 not found; skipped");
        };
        let dir = crate::test_dir("render");
        std::fs::create_dir_all(dir.join("n")).unwrap();
        let note = "# Board\n\n```{python}\n#| include: false\nfrom acme_reports import company\n```\n\n```{python}\n#| echo: false\ncompany.profitloss(year=2025)\n```\n";
        std::fs::write(dir.join("n/board.md"), note).unwrap();
        std::fs::write(dir.join("n/-draft.md"), "dash\n").unwrap();
        std::fs::write(dir.join("n/my note.md"), "space\n").unwrap();
        let vault = katib_core::Vault::open(&dir).unwrap();
        let mut index = katib_core::Index::open(&vault).unwrap();
        index.sync(&vault).unwrap();
        // As the pane does: run the cells, keep the response; then as export does.
        let cells = katib_core::compute::note_cells(note);
        let ipynb = run(&stub.url, None, katib_core::compute::notebook(&cells)).unwrap();
        katib_core::compute::store(&vault, "n/board", &ipynb).unwrap();
        let record = katib_core::compute::load(&vault, "n/board").unwrap();
        let mut staged = export::stage(&vault, &index, "n/board").unwrap();
        staged.with_outputs(&vault, &record).unwrap();
        let bytes = render(
            &stub.url,
            None,
            export::bundle(&staged, Format::Gfm).unwrap(),
        )
        .unwrap();
        let saved = export::save(&staged, Format::Gfm, &bytes).unwrap();
        let text = std::fs::read_to_string(&saved).unwrap();
        assert!(
            text.contains("# Board") && text.contains("Operating profit"),
            "{text}"
        );
        assert!(
            !text.contains("company.profitloss") && !text.contains("import"),
            "{text}"
        );
        let pptx = render(
            &stub.url,
            None,
            export::bundle(&staged, Format::Pptx).unwrap(),
        )
        .unwrap();
        assert!(pptx.starts_with(b"PK"), "a pptx is a zip");
        drop(staged);
        // Names Quarto would read as options, or the stub's output check refuses.
        for (id, text) in [("n/-draft", "dash"), ("n/my note", "space")] {
            let staged = export::stage(&vault, &index, id).unwrap();
            let bytes = render(
                &stub.url,
                None,
                export::bundle(&staged, Format::Gfm).unwrap(),
            )
            .unwrap_or_else(|e| panic!("{id}: {e}"));
            assert!(String::from_utf8_lossy(&bytes).contains(text), "{id}");
        }
        let _ = std::fs::remove_dir_all(&dir);

        for (bundle, why) in [
            (
                r#"{"input": "a.qmd", "to": "gfm", "output": "a.md", "files": {"../a.qmd": ""}}"#,
                "outside the bundle",
            ),
            (
                r#"{"input": "/etc/hosts", "to": "gfm", "output": "a.md", "files": {}}"#,
                "no such input",
            ),
            (
                r#"{"input": "a.qmd", "to": "gfm", "output": "../a.md", "files": {"a.qmd": ""}}"#,
                "not allowed",
            ),
            (
                r#"{"input": "a.qmd", "to": "latex", "output": "a.tex", "files": {"a.qmd": ""}}"#,
                "not offered",
            ),
        ] {
            let err = render(&stub.url, None, bundle.into()).unwrap_err();
            assert!(err.contains("400") && err.contains(why), "{err}");
        }
    }

    /// An R cell calling a catalog function, run, and R calls the service must refuse.
    /// Runs where the service has an R kernel, such as the container image.
    #[test]
    fn r_cells_run_where_the_service_has_r() {
        use katib_core::compute;
        let Some(stub) = Stub::start() else {
            return eprintln!("python3 not found; skipped");
        };
        // The stub lists an R package only where it has R; `json.dumps` spaces the pair so.
        let catalog = text(request(&stub.url, "/v1/catalog", None, None).unwrap()).unwrap();
        if !catalog.contains(r#""language": "r""#) {
            return eprintln!("the service has no R kernel; skipped");
        }
        let note = "# Board\n\n```{r}\n#| include: false\nlibrary(acmereports)\n```\n\n```{r}\nprofitloss(year = 2025, unit = \"m\")\n```\n";
        let cells = compute::note_cells(note);
        let ipynb = run(&stub.url, None, compute::notebook(&cells)).unwrap();
        let dir = crate::test_dir("r");
        std::fs::create_dir_all(&dir).unwrap();
        let vault = katib_core::Vault::open(&dir).unwrap();
        let record = compute::read_record(&vault, &ipynb).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let outputs = record.outputs(&cells[1].code, 0).unwrap();
        assert!(
            matches!(&outputs[0], compute::Output::Markdown(m) if m.contains("2025 (m)") && m.contains("Operating profit")),
            "{outputs:?}"
        );
        let other =
            "```{r}\n#| include: false\nlibrary(acmereports)\n```\n\n```{r}\nsystem(\"id\")\n```\n";
        let cells = compute::note_cells(other);
        // katib sends every cell; the service tells `system` from a package's function.
        let err = run(&stub.url, None, compute::notebook(&cells)).unwrap_err();
        assert!(
            err.contains("403") && err.contains("not a catalog function"),
            "{err}"
        );
        let setup = "```{r}\n#| include: false\nlibrary(acmereports)\n```\n\n";
        for (query, why) in [
            ("profitloss(year = 1999)", "year must be one of 2025, 2026"),
            ("profitloss(yr = 2026)", "no parameter yr"),
            (
                "profitloss(unit = \"x, year = 1\")",
                "unit must be one of k, m",
            ),
            ("profitloss(year = TRUE)", "year must be of type int"),
            ("report$pl(1)", "report$pl is not in the catalog"),
        ] {
            let text = format!("{setup}```{{r}}\n{query}\n```\n");
            let err = run(
                &stub.url,
                None,
                compute::notebook(&compute::note_cells(&text)),
            )
            .unwrap_err();
            assert!(err.contains("403") && err.contains(why), "{query}: {err}");
        }
        let text = "```{r}\n#| include: false\nlibrary(stats)\n```\n";
        let err = run(
            &stub.url,
            None,
            compute::notebook(&compute::note_cells(text)),
        )
        .unwrap_err();
        assert!(err.contains("package stats is not in the catalog"), "{err}");
    }

    #[test]
    fn a_token_goes_only_to_the_service_it_names() {
        let keys = "# work\nhttps://c.example.com t0k\n\nhttp://127.0.0.1:8765  local\n";
        let token = |url| token_for(keys, url).unwrap();
        assert_eq!(token("https://c.example.com").as_deref(), Some("t0k"));
        assert_eq!(token("https://c.example.com:443/v").as_deref(), Some("t0k"));
        assert_eq!(token("http://127.0.0.1:8765").as_deref(), Some("local"));
        // Another host, scheme or port gets nothing.
        assert_eq!(token("https://evil.example.com"), None);
        assert_eq!(token("http://c.example.com"), None);
        assert_eq!(token("https://c.example.com:8443"), None);
        assert_eq!(token("http://127.0.0.1:9999"), None);
        assert_eq!(token_for("", "https://c.example.com").unwrap(), None);
        // A bare token, as compute.key held before, names no service: it is not sent.
        let err = token_for("t0k\n", "https://c.example.com").unwrap_err();
        assert!(err.contains("<service url> <token>"), "{err}");
        assert!(token_for("c.example.com t0k", "https://c.example.com").is_err());
    }

    #[test]
    fn dev_mode_replaces_the_vaults_service() {
        let url = Some("https://c.example.com".to_owned());
        assert_eq!(
            Service::choose(url.clone(), false),
            Some(Service::Url("https://c.example.com".into()))
        );
        assert_eq!(Service::choose(url, true), Some(Service::Dev));
        assert_eq!(Service::choose(None, true), Some(Service::Dev));
        assert_eq!(Service::choose(None, false), None);
    }

    /// The dev stub runs any cell, with this machine's interpreters, and exits when its
    /// standard input closes.
    #[test]
    fn the_dev_stub_runs_any_cell_and_exits_with_katib() {
        let script = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../compute-stub/stub.py"
        ));
        let Ok(mut stub) = start_stub("python3", script, std::iter::empty()) else {
            return eprintln!("python3 not found; skipped");
        };
        let note = "```{python}\nx = 21\nx * 2\n```\n";
        let cells = katib_core::compute::note_cells(note);
        let ipynb = run(&stub.url, None, katib_core::compute::notebook(&cells)).unwrap();
        assert!(ipynb.contains("\"42\""), "{ipynb}");
        drop(stub.child.stdin.take());
        let mut exited = None;
        for _ in 0..100 {
            exited = stub.child.try_wait().unwrap();
            if exited.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(exited.is_some_and(|s| s.success()), "{exited:?}");
        let refused = start_stub("python3", script, ["--host", "0.0.0.0"].into_iter());
        assert!(refused.is_err());
    }

    #[test]
    fn an_unreachable_service_is_an_error() {
        // Bound then dropped: nothing listens there.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert!(run(&format!("http://127.0.0.1:{port}"), None, "{}".into()).is_err());
    }
}
