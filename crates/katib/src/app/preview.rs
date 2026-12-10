//! A preview of a note in the browser, as `quarto preview` gives: the note rendered to
//! HTML with its cached cell outputs, rendered again on each save and each run of its
//! cells. The page reloads itself (`export::reload_on_change`).

use std::sync::atomic::AtomicBool;

use gpui_kit::component::{WindowExt as _, notification::Notification};
use gpui_kit::*;
use katib_core::{
    compute,
    export::{self, ExportError, Format},
};

use super::{Katib, notify_error};
use crate::compute::Service;

/// The note being previewed.
pub(super) struct Previewing {
    id: String,
    /// Of the last render; the page reloads when it changes.
    version: u64,
    /// Whether the page is open in the browser.
    opened: bool,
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

impl Katib {
    /// Preview the open note in the browser; open its page again if it is already previewed.
    pub(super) fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.open_id(cx) else {
            return;
        };
        self.save_open(cx);
        match &mut self.previewing {
            Some(p) if p.id == id => p.opened = false,
            _ => {
                self.previewing = Some(Previewing {
                    id,
                    version: 0,
                    opened: false,
                    rendering: false,
                    again: None,
                })
            }
        }
        self.render_preview(Trigger::Command, window, cx);
    }

    /// Render the preview again if note `id` is the one previewed.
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
        p.rendering = true;
        p.version += 1;
        let (version, open) = (p.version, !p.opened);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let cancel = AtomicBool::new(false);
                    let path = match export::in_process(&staged, Format::Html) {
                        true => export::render_in_process(&staged, Format::Html, &cancel)
                            .or_else(|_| export::render(&staged, Format::Html, false, &cancel)),
                        false => export::render(&staged, Format::Html, false, &cancel),
                    }?;
                    export::reload_on_change(&path, version)?;
                    Ok::<_, ExportError>(path)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(p) = this.previewing.as_mut().filter(|p| p.id == id) else {
                    return;
                };
                p.rendering = false;
                let again = p.again.take();
                match result {
                    Ok(path) if open => {
                        p.opened = true;
                        cx.open_with_system(&path);
                        window.push_notification(
                            Notification::info(format!(
                                "Previewing {id} in the browser; each save updates it"
                            )),
                            cx,
                        );
                    }
                    Ok(_) => {}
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
