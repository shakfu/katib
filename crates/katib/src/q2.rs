//! q2's marks in live mode: one `q2 lsp` per window, shared by its tabs
//! (`katib_core::q2`). Each tab sends its text on every change, saved or not, and
//! receives q2's issues of the latest text it sent.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui_kit::*;
use katib_core::{
    md::Issue,
    q2::{self, Lsp, Published},
};

/// How long after q2 fails to start, or stops, it is not started again.
const RETRY: Duration = Duration::from_secs(10);

/// q2's issues of note `path` while it held `text`.
pub struct Issues {
    pub path: PathBuf,
    pub text: String,
    pub issues: Vec<Issue>,
}

#[derive(Default)]
pub struct Q2 {
    lsp: Option<Lsp>,
    /// Each open note's last version sent, and its text then; by absolute path, as q2
    /// names them.
    docs: HashMap<PathBuf, (i64, String)>,
    /// When q2 was last started.
    started: Option<Instant>,
    _published: Option<Task<()>>,
}

impl EventEmitter<Issues> for Q2 {}

impl Q2 {
    /// Note `path` now holds `text`: open it in q2, or send the change.
    pub fn send(&mut self, path: &Path, text: &str, cx: &mut Context<Self>) {
        let Ok(path) = std::path::absolute(path) else {
            return;
        };
        let version = self.docs.get(&path).map_or(1, |(v, _)| v + 1);
        let known = self.docs.contains_key(&path);
        self.docs.insert(path.clone(), (version, text.to_owned()));
        if !self.lsp.as_mut().is_some_and(Lsp::running) {
            return self.start(cx);
        }
        let Some(lsp) = &mut self.lsp else {
            return;
        };
        let sent = match known {
            true => lsp.change(&path, version, text),
            false => lsp.open(&path, version, text),
        };
        if sent.is_err() {
            self.lsp = None;
        }
    }

    /// Note `path` is no longer open.
    pub fn close(&mut self, path: &Path) {
        let Ok(path) = std::path::absolute(path) else {
            return;
        };
        if self.docs.remove(&path).is_some()
            && let Some(lsp) = &mut self.lsp
        {
            let _ = lsp.close(&path);
        }
    }

    /// Start q2 with every open note, unless it was started within `RETRY`.
    fn start(&mut self, cx: &mut Context<Self>) {
        self.lsp = None;
        if self.started.is_some_and(|t| t.elapsed() < RETRY) {
            return;
        }
        self.started = Some(Instant::now());
        let (tx, rx) = async_channel::unbounded::<Published>();
        let Ok(mut lsp) = Lsp::start(move |p| {
            let _ = tx.send_blocking(p);
        }) else {
            // No q2: live mode marks only what katib finds.
            return;
        };
        for (path, (version, text)) in &self.docs {
            let _ = lsp.open(path, *version, text);
        }
        self.lsp = Some(lsp);
        self._published = Some(cx.spawn(async move |this, cx| {
            while let Ok(p) = rx.recv().await {
                if this.update(cx, |this, cx| this.published(p, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    /// q2's diagnostics, if they are for the latest text sent.
    fn published(&mut self, p: Published, cx: &mut Context<Self>) {
        let Some((version, text)) = self.docs.get(&p.path) else {
            return;
        };
        if p.version != Some(*version) {
            return;
        }
        let issues = q2::issues(text, &p.diagnostics);
        cx.emit(Issues {
            path: p.path,
            text: text.clone(),
            issues,
        });
    }
}
