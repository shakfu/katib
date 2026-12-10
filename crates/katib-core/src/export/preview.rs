//! A note previewed in the browser. With q2, a resident `q2 preview` serves the staged
//! note and patches the page when katib writes it again (`Q2Preview`). Without q2, the
//! note is rendered to a file that reloads itself (`reload_on_change`).

use std::{
    fs,
    io::{BufRead as _, BufReader},
    net::{TcpStream, ToSocketAddrs as _},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use super::{ExportError, Staged, escape_q2_quotes, find_program, private_dir, search_path};

/// How long `q2 preview` may take to print its address.
const START: Duration = Duration::from_secs(15);

/// Kills `"$@"` when katib's end of stdin closes, even if katib crashed, and exits when
/// it does. A background job's stdin is `/dev/null` unless redirected, hence fd 3.
const GUARD: &str =
    "exec 3<&0; \"$@\" <&- & p=$!; (cat <&3 >/dev/null; kill $p 2>/dev/null) & wait $p";

/// A running `q2 preview` of one note. Dropping it stops q2 and removes its folder.
#[derive(Debug)]
pub struct Q2Preview {
    child: Child,
    /// Holds `site`, which q2 watches, and q2's log.
    dir: PathBuf,
    site: PathBuf,
    url: String,
}

impl Q2Preview {
    /// Copy `staged` into a new folder and start `q2 preview` on it. `NoQuarto` if q2 is
    /// not installed.
    pub fn start(staged: &Staged) -> Result<Self, ExportError> {
        let q2 = find_program("q2").ok_or(ExportError::NoQuarto)?;
        let dir = private_dir("preview")?;
        let site = dir.join("site");
        let log = dir.join("q2.log");
        let page = staged
            .input
            .strip_prefix(&staged.dir)
            .unwrap_or(&staged.input);
        let started = publish(staged, &site, &q2).and_then(|()| {
            let io = |e| ExportError::Io(log.clone(), e);
            let mut cmd = if cfg!(unix) {
                let mut c = Command::new("sh");
                c.args(["-c", GUARD, "sh"]).arg(&q2);
                c
            } else {
                Command::new(&q2)
            };
            // `./` so q2 does not read a name starting with `-` as an option.
            cmd.current_dir(&site)
                .arg("preview")
                .arg(Path::new(".").join(page))
                .arg("--no-browser")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(fs::File::create(&log).map_err(io)?);
            if let Some(path) = search_path() {
                cmd.env("PATH", path);
            }
            cmd.spawn().map_err(io)
        });
        let mut child = match started {
            Ok(child) => child,
            Err(e) => {
                let _ = fs::remove_dir_all(&dir);
                return Err(e);
            }
        };
        let deadline = Instant::now() + START;
        let url = child.stdout.take().and_then(read_url);
        let mut preview = Self {
            child,
            dir,
            site,
            url: url.unwrap_or_default(),
        };
        if !preview.url.is_empty() && preview.listening(deadline) {
            return Ok(preview);
        }
        let _ = preview.child.kill();
        let _ = preview.child.wait();
        let text = fs::read_to_string(&log).unwrap_or_default();
        Err(ExportError::Q2(format!(
            "q2 preview did not start: {}",
            super::log_error(&text)
        )))
    }

    /// The page's address.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The folder q2 watches; `publish` writes there.
    pub fn site(&self) -> &Path {
        &self.site
    }

    /// Whether q2 accepts connections before `deadline`. It prints its address about
    /// 30 ms before, and a browser opened then shows an error.
    fn listening(&mut self, deadline: Instant) -> bool {
        let Some(host) = self
            .url
            .strip_prefix("http://")
            .and_then(|r| r.split('/').next())
            .and_then(|h| h.to_socket_addrs().ok()?.next())
        else {
            return false;
        };
        while Instant::now() < deadline && self.running() {
            if TcpStream::connect_timeout(&host, Duration::from_millis(100)).is_ok() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    /// Whether q2 is still running.
    pub fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Q2Preview {
    fn drop(&mut self) {
        // Closing stdin stops q2 through the guard; the kill covers Windows.
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The first address `q2 preview` prints, as `→ http://127.0.0.1:<port>/?page=...`, or
/// `None` if it exits or takes longer than `START`.
fn read_url(out: impl std::io::Read + Send + 'static) -> Option<String> {
    let (tx, rx) = mpsc::channel();
    // Reads on after the address, so that q2's later writes find an open pipe.
    std::thread::spawn(move || {
        let mut sent = false;
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if !sent && let Some(at) = line.find("http://") {
                let url = line[at..]
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_owned();
                sent = tx.send(url).is_ok();
            }
        }
    });
    rx.recv_timeout(START).ok()
}

/// Write `staged` as q2 reads it into `site`, the folder a `q2 preview` watches, with the
/// lone quotes q2 rejects escaped. Only files that changed are rewritten, each by a rename,
/// so q2's watcher sees no half-written file and no change where there is none. Takes
/// about 20 ms and runs a process: call it off the UI thread.
pub fn publish(staged: &Staged, site: &Path, q2: &Path) -> Result<(), ExportError> {
    staged.write_q2_inputs()?;
    escape_q2_quotes(staged, q2, &std::sync::atomic::AtomicBool::new(false))?;
    for from in staged.files()? {
        let rel = from.strip_prefix(&staged.dir).unwrap_or(&from);
        let to = site.join(rel);
        let bytes = fs::read(&from).map_err(|e| ExportError::Io(from.clone(), e))?;
        if fs::read(&to).is_ok_and(|old| old == bytes) {
            continue;
        }
        let io = |e| ExportError::Io(to.clone(), e);
        fs::create_dir_all(to.parent().unwrap_or(site)).map_err(io)?;
        let tmp = to.with_added_extension("katib-tmp");
        fs::write(&tmp, &bytes).map_err(io)?;
        fs::rename(&tmp, &to).map_err(io)?;
    }
    Ok(())
}

/// Make the page at `html` reload itself once a later call gives a new `version`. The page
/// loads `<name>.reload.js` beside it each second, since a browser lets a `file://` page
/// load a script but not fetch a file; that script reloads it when the versions differ.
pub fn reload_on_change(html: &Path, version: u64) -> Result<(), ExportError> {
    let io = |p: &Path| {
        let p = p.to_owned();
        move |e| ExportError::Io(p, e)
    };
    let name = html.file_name().unwrap_or_default().to_string_lossy();
    let script = html.with_file_name(format!("{name}.reload.js"));
    let page = fs::read_to_string(html).map_err(io(html))?;
    let watch = format!(
        "<script>(function () {{\n\
         window.katibReload = function (v) {{ if (v !== {version}) location.reload(); }};\n\
         setInterval(function () {{\n\
           var s = document.createElement(\"script\");\n\
           s.src = {src:?} + \"?\" + Date.now();\n\
           s.onload = s.onerror = function () {{ s.remove(); }};\n\
           document.head.appendChild(s);\n\
         }}, 1000);\n\
         }})();</script>\n",
        src = format!("{name}.reload.js"),
    );
    let page = match page.rfind("</body>") {
        Some(at) => format!("{}{watch}{}", &page[..at], &page[at..]),
        None => page + &watch,
    };
    fs::write(html, page).map_err(io(html))?;
    fs::write(&script, format!("katibReload({version});\n")).map_err(io(&script))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Index, Vault, export::stage, test_dir::TempDir};
    use std::io::Write as _;

    fn setup(name: &str, files: &[(&str, &str)]) -> (TempDir, Vault, Index) {
        let dir = TempDir::new(name);
        for (p, t) in files {
            dir.write(p, t);
        }
        let vault = Vault::open(&dir.0).unwrap();
        let mut index = Index::open(&vault).unwrap();
        index.sync(&vault).unwrap();
        (dir, vault, index)
    }

    /// Runs only where q2 is installed.
    #[test]
    fn publishing_writes_the_plain_note_and_its_files_and_keeps_what_is_unchanged() {
        let Some(q2) = find_program("q2") else {
            return;
        };
        let (d, vault, index) = setup(
            "preview-publish",
            &[
                ("img/a.png", "png"),
                ("n/note.md", "# A\n\n![x](../img/a.png)\n"),
            ],
        );
        let site = d.0.join("site");
        publish(&stage(&vault, &index, "n/note").unwrap(), &site, &q2).unwrap();
        let note = fs::read_to_string(site.join("n/note.qmd")).unwrap();
        assert!(
            note.starts_with("---\nengine: markdown\n---\n# A\n"),
            "{note}"
        );
        assert!(
            fs::read_to_string(site.join("_quarto.yml"))
                .unwrap()
                .contains("^2")
        );
        // A file publishing leaves alone keeps what was written there.
        fs::write(site.join("img/a.png"), "png").unwrap();
        let before = fs::metadata(site.join("img/a.png"))
            .unwrap()
            .modified()
            .unwrap();
        d.write("n/note.md", "# B\n\n![x](../img/a.png)\n");
        std::thread::sleep(Duration::from_millis(20));
        publish(&stage(&vault, &index, "n/note").unwrap(), &site, &q2).unwrap();
        let after = fs::metadata(site.join("img/a.png"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(before, after);
        assert!(
            fs::read_to_string(site.join("n/note.qmd"))
                .unwrap()
                .contains("# B")
        );
        assert!(!site.join("n/note.qmd.katib-tmp").exists());
        assert!(!site.join("q2-check.log").exists());
    }

    /// Runs only where q2 is installed.
    #[test]
    fn a_previewed_note_has_the_quotes_q2_rejects_escaped() {
        let Some(q2) = find_program("q2") else {
            return;
        };
        let text =
            "- [ ] Official 5\" DSI touchscreen\n\n| Item | Cost |\n|---|---|\n| 5\" DSI | 40 |\n";
        let (d, vault, index) = setup("preview-quotes", &[("Idea Box/n.md", text)]);
        let site = d.0.join("site");
        publish(&stage(&vault, &index, "Idea Box/n").unwrap(), &site, &q2).unwrap();
        let note = fs::read_to_string(site.join("Idea Box/n.qmd")).unwrap();
        assert!(
            note.contains("Official 5\\\" DSI") && note.contains("| 5\\\" DSI |"),
            "{note}"
        );
    }

    #[test]
    fn a_preview_reloads_when_its_version_changes() {
        let dir = TempDir::new("preview-reload");
        dir.write("n/note.html", "<html><body><p>Hi</p></body></html>");
        let page = dir.0.join("n/note.html");
        reload_on_change(&page, 7).unwrap();
        let html = fs::read_to_string(&page).unwrap();
        assert!(html.starts_with("<html><body><p>Hi</p><script>"), "{html}");
        assert!(html.ends_with("</script>\n</body></html>"), "{html}");
        assert!(html.contains("if (v !== 7) location.reload()"), "{html}");
        assert!(
            html.contains("s.src = \"note.html.reload.js\" + \"?\""),
            "{html}"
        );
        let script = dir.0.join("n/note.html.reload.js");
        assert_eq!(fs::read_to_string(&script).unwrap(), "katibReload(7);\n");
    }

    /// The HTTP status line `url`'s server answers with, or `None` if none answers.
    fn status(url: &str) -> Option<String> {
        let host = url.strip_prefix("http://")?.split('/').next()?;
        let mut s = TcpStream::connect(host).ok()?;
        write!(s, "GET / HTTP/1.0\r\nHost: {host}\r\n\r\n").ok()?;
        BufReader::new(s).lines().next()?.ok()
    }

    /// Runs only where q2 is installed.
    #[test]
    fn q2_serves_the_note_until_dropped_and_a_crash_shows() {
        if find_program("q2").is_none() {
            return;
        }
        let (_d, vault, index) = setup("preview-q2", &[("n/my note.md", "# A\n")]);
        let staged = stage(&vault, &index, "n/my note").unwrap();
        let mut preview = Q2Preview::start(&staged).unwrap();
        let url = preview.url().to_owned();
        assert!(url.contains("?page="), "{url}");
        let first = status(&url);
        assert!(
            first.as_ref().is_some_and(|s| s.contains(" 200 ")),
            "{url}: {first:?}"
        );
        assert!(preview.running());
        let q2 = find_program("q2").unwrap();
        publish(&staged, preview.site(), &q2).unwrap();
        let dir = preview.dir.clone();
        drop(preview);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(status(&url), None, "q2 still serves {url}");
        assert!(!dir.exists());

        let mut preview = Q2Preview::start(&staged).unwrap();
        let _ = preview.child.kill();
        let _ = preview.child.wait();
        assert!(!preview.running());
    }
}
