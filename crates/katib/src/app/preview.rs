//! A preview of a note in the browser, as `quarto preview` gives: the note with its
//! cached cell outputs, updated on each save and each run of its cells. A resident
//! `q2 preview` serves it and patches the page (`export::preview::Q2Preview`). Without
//! q2, Quarto renders it to a file that reloads itself.

use std::{path::PathBuf, sync::atomic::AtomicBool};

use gpui_kit::component::{WindowExt as _, notification::Notification};
use gpui_kit::*;
use katib_core::{
    compute,
    export::{
        self, ExportError, Format, Staged,
        preview::{Q2Preview, publish, reload_on_change},
    },
};

use super::{Katib, notify_error};
use crate::compute::Service;

/// The note being previewed.
pub(super) struct Previewing {
    id: String,
    /// The q2 server; dropping it stops q2.
    server: Option<Q2Preview>,
    /// Of the last file render, without q2; the page reloads when it changes.
    version: u64,
    /// Whether the page is open in the browser.
    opened: bool,
    /// Whether q2 is starting or Quarto is rendering.
    rendering: bool,
    /// What asked for a render while one ran.
    again: Option<Trigger>,
}

/// What asked for a render.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Trigger {
    Command,
    /// The note was saved; its cells may be running again.
    Saved,
    /// A run of its cells ended.
    Ran,
}

/// What a background start or render gave.
enum Shown {
    Q2(Q2Preview),
    File(PathBuf),
}

impl Katib {
    /// Preview the open note in the browser; open its page again if it is already previewed.
    pub(super) fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.open_id(cx) else {
            return;
        };
        self.save_open(cx);
        match &mut self.previewing {
            Some(p) if p.id == id => p.opened = false,
            // Replacing a preview stops its q2.
            _ => {
                self.previewing = Some(Previewing {
                    id,
                    server: None,
                    version: 0,
                    opened: false,
                    rendering: false,
                    again: None,
                })
            }
        }
        self.render_preview(Trigger::Command, window, cx);
    }

    /// Update the preview if note `id` is the one previewed.
    pub(super) fn preview_changed(
        &mut self,
        id: &str,
        trigger: Trigger,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.previewing.as_ref().is_some_and(|p| p.id == id) {
            self.render_preview(trigger, window, cx);
        }
    }

    /// Write `staged` where the running q2 server watches, off the UI thread: it runs q2
    /// to find the quotes to escape.
    fn publish_preview(&mut self, staged: Staged, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.previewing else {
            return;
        };
        let (Some(server), Some(q2)) = (&p.server, export::find_program("q2")) else {
            return;
        };
        let (id, site) = (p.id.clone(), server.site().to_owned());
        p.rendering = true;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move { publish(&staged, &site, &q2) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(p) = this.previewing.as_mut().filter(|p| p.id == id) else {
                    return;
                };
                p.rendering = false;
                if let Err(e) = result {
                    notify_error(window, cx, e.to_string());
                }
                if let Some(trigger) = p.again.take() {
                    this.render_preview(trigger, window, cx);
                }
            });
        })
        .detach();
    }

    fn render_preview(&mut self, trigger: Trigger, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.previewing else {
            return;
        };
        if p.rendering {
            // A save does not displace a command or a run, which render with outputs.
            p.again = match (p.again, trigger) {
                (Some(t), Trigger::Saved) => Some(t),
                _ => Some(trigger),
            };
            return;
        }
        let id = p.id.clone();
        if let Err(e) = self.index.borrow_mut().sync(&self.vault) {
            return notify_error(window, cx, e.to_string());
        }
        let out = match self.vault.katib_dir() {
            Ok(dir) => dir.join("cache/preview"),
            Err(e) => return notify_error(window, cx, e.to_string()),
        };
        let mut staged = match export::stage_into(&self.vault, &self.index.borrow(), &id, &out) {
            Ok(staged) => staged,
            Err(e) => return notify_error(window, cx, e.to_string()),
        };
        if Service::for_vault(self.config.compute.clone()).is_some() {
            let record = compute::load(&self.vault, &id).unwrap_or_default();
            // Results not ready: after a save the cells are running, and their end renders
            // again; otherwise the cells show their code.
            if staged.with_outputs(&self.vault, &record).is_err() && trigger == Trigger::Saved {
                return;
            }
        }
        let Some(p) = &mut self.previewing else {
            return;
        };
        if let Some(server) = &mut p.server {
            if server.running() {
                if !p.opened {
                    p.opened = true;
                    cx.open_url(server.url());
                }
                return self.publish_preview(staged, window, cx);
            }
            p.server = None;
            window.push_notification(
                Notification::warning("q2 preview stopped; starting it again"),
                cx,
            );
            p.opened = false;
        }
        p.rendering = true;
        p.version += 1;
        let version = p.version;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let q2_error = match Q2Preview::start(&staged) {
                        Ok(server) => return Ok(Shown::Q2(server)),
                        Err(e) => e,
                    };
                    let cancel = AtomicBool::new(false);
                    let file = export::render(&staged, Format::Html, false, &cancel)
                        .and_then(|path| reload_on_change(&path, version).map(|()| path));
                    match (file, q2_error) {
                        // Neither is installed: say that Quarto is missing.
                        (Err(ExportError::NoQuarto), ExportError::NoQuarto) => {
                            Err(ExportError::NoQuarto)
                        }
                        (Err(ExportError::NoQuarto), e) => Err(e),
                        (file, _) => file.map(Shown::File),
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(p) = this.previewing.as_mut().filter(|p| p.id == id) else {
                    return;
                };
                p.rendering = false;
                let again = p.again.take();
                let open = !p.opened;
                match result {
                    Ok(shown) => {
                        let by = match shown {
                            Shown::Q2(server) => {
                                if open {
                                    cx.open_url(server.url());
                                }
                                p.server = Some(server);
                                "q2"
                            }
                            Shown::File(path) => {
                                if open {
                                    cx.open_with_system(&path);
                                }
                                "Quarto"
                            }
                        };
                        p.opened = true;
                        if open {
                            window.push_notification(
                                Notification::info(format!(
                                    "Previewing {id} in the browser with {by}; each save \
                                     updates it"
                                )),
                                cx,
                            );
                        }
                    }
                    Err(e) => notify_error(window, cx, e.to_string()),
                }
                if let Some(trigger) = again {
                    this.render_preview(trigger, window, cx);
                }
            });
        })
        .detach();
    }
}
