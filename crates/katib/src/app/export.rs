//! Exporting the open note with Quarto (`katib_core::export`). "Export"
//! never runs the note's code; "Run and export" does, and says so first.
//!
//! With a compute service, "Export" shows cells' cached results, and
//! renders with the local `quarto` if there is one, else on the service
//! (docs/dev/computations.md section 8). "Run and export" stays local.
//!
//! A plain HTML or Reveal.js export renders with a `q2` process first, and
//! falls back to the above if q2 fails (docs/dev/q2-integration.md).

use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    notification::Notification,
    v_flex,
};
use gpui_kit::*;
use katib_core::{
    Index, Vault, VaultError, compute,
    export::{self, ExportError, Format},
    github,
};

use super::{Katib, notify_error};
use crate::compute::Service;

/// The export in progress.
pub(super) struct Exporting {
    label: String,
    cancel: Arc<AtomicBool>,
}

/// Names the export folder; `make run` sets it to the repository's `build/out/`.
const OUT_VAR: &str = "KATIB_OUT";

/// Where exports go: `var` (the value of `KATIB_OUT`) if set, relative to the working
/// folder, else the vault's `.katib/out/`.
fn out_dir(vault: &Vault, var: Option<OsString>) -> Result<PathBuf, VaultError> {
    match var.filter(|v| !v.is_empty()) {
        Some(dir) => std::path::absolute(&dir).map_err(|e| VaultError::Io(dir.into(), e)),
        None => Ok(vault.katib_dir()?.join("out")),
    }
}

/// What rendered an export.
enum By {
    Q2,
    Quarto,
    Service,
}

impl Katib {
    /// Ask for a format, then export the open note; `run` executes its code.
    pub(super) fn prompt_export(&mut self, run: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_id(cx).is_none() {
            return;
        }
        let this = cx.weak_entity();
        let shown = match out_dir(&self.vault, std::env::var_os(OUT_VAR)) {
            Ok(out) => out
                .strip_prefix(self.vault.root())
                .unwrap_or(&out)
                .display()
                .to_string(),
            Err(e) => return notify_error(window, cx, e.to_string()),
        };
        let (title, hint) = if run {
            (
                "Run and export note",
                "Runs the note's code cells as you, in its folder, with your files and network."
                    .to_owned(),
            )
        } else if Service::for_vault(self.config.compute.clone()).is_some() {
            (
                "Export note",
                format!(
                    "Code cells show their last results; nothing runs. The file goes to \
                     {shown} and opens."
                ),
            )
        } else {
            (
                "Export note",
                format!("Code cells are shown, not run. The file goes to {shown} and opens."),
            )
        };
        window.open_dialog(cx, move |dialog, _, cx| {
            let buttons = Format::ALL.into_iter().enumerate().map(|(ix, format)| {
                let this = this.clone();
                Button::new(("export-format", ix))
                    .label(format.label())
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        let _ = this.update(cx, |this, cx| this.export(format, run, window, cx));
                    })
            });
            dialog.title(title).w(px(480.)).child(
                v_flex()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(hint.clone()),
                    )
                    .child(h_flex().gap_2().flex_wrap().children(buttons)),
            )
        });
    }

    fn export(&mut self, format: Format, run: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.exporting.is_some() {
            return notify_error(window, cx, "An export is already running".into());
        }
        let Some(id) = self.open_id(cx) else {
            return;
        };
        // Export what the editor shows, with links resolved as they are now.
        self.save_open(cx);
        if let Err(e) = self.index.borrow_mut().sync(&self.vault) {
            return notify_error(window, cx, e.to_string());
        }
        let out = match out_dir(&self.vault, std::env::var_os(OUT_VAR)) {
            Ok(out) => out,
            Err(e) => return notify_error(window, cx, e.to_string()),
        };
        let mut staged = match export::stage_into(&self.vault, &self.index.borrow(), &id, &out) {
            Ok(staged) => staged,
            Err(e) => return notify_error(window, cx, e.to_string()),
        };
        let service = Service::for_vault(self.config.compute.clone());
        if service.is_some() && !run {
            let record = compute::load(&self.vault, &id).unwrap_or_default();
            if let Err(e) = staged.with_outputs(&self.vault, &record) {
                return notify_error(window, cx, e.to_string());
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let verb = if run { "Running" } else { "Exporting" };
        self.exporting = Some(Exporting {
            label: format!("{verb} {} as {}", id, format.label()),
            cancel: cancel.clone(),
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    // q2 first; Quarto renders what it fails on.
                    let mut q2_error = None;
                    if !run && export::q2_renders(&staged, format) {
                        match export::render_q2(&staged, format, &cancel) {
                            Ok(path) => return Ok((path, By::Q2)),
                            Err(ExportError::Cancelled) => return Err(ExportError::Cancelled),
                            // No q2 installed: go on as if it were not tried.
                            Err(ExportError::NoQuarto) => {}
                            Err(e) => q2_error = Some(e),
                        }
                    }
                    // Plain renders run no code, so the service's Quarto stands in for a
                    // missing local one. A run stays local: the service may refuse the code.
                    let result = match service {
                        Some(service) if !run && export::find_quarto().is_none() => {
                            let bundle = export::bundle(&staged, format)?;
                            let (url, token) = service.endpoint().map_err(ExportError::Compute)?;
                            let bytes = crate::compute::render(&url, token.as_deref(), bundle)
                                .map_err(ExportError::Compute)?;
                            if cancel.load(Ordering::Relaxed) {
                                return Err(ExportError::Cancelled);
                            }
                            export::save(&staged, format, &bytes).map(|p| (p, By::Service))
                        }
                        _ => export::render(&staged, format, run, &cancel).map(|p| (p, By::Quarto)),
                    };
                    match (result, q2_error) {
                        (Err(ExportError::NoQuarto), Some(e)) => Err(e),
                        (result, _) => result,
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.exporting = None;
                cx.notify();
                match result {
                    Ok((path, by)) => {
                        cx.open_with_system(&path);
                        let root = this.vault.root().canonicalize();
                        let root = root.as_deref().unwrap_or(this.vault.root());
                        let shown = path.strip_prefix(root).unwrap_or(&path);
                        let by = match by {
                            By::Q2 => ", rendered by q2",
                            By::Quarto => "",
                            By::Service => ", rendered by the compute service",
                        };
                        window.push_notification(
                            Notification::info(format!("Exported to {}{by}", shown.display())),
                            cx,
                        );
                    }
                    Err(ExportError::Cancelled) => {}
                    Err(e) => notify_error(window, cx, e.to_string()),
                }
            });
        })
        .detach();
    }

    /// Ask for a folder, then write the vault there as GitHub renders it
    /// (`katib_core::github`). The folder rules are checked before writing.
    pub(super) fn export_github(
        &mut self,
        style: github::Style,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_open(cx);
        if let Err(e) = self.index.borrow_mut().sync(&self.vault) {
            return notify_error(window, cx, e.to_string());
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Export".into()),
        });
        let vault = self.vault.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = picked.await else {
                return;
            };
            let Some(dest) = paths.pop() else {
                return;
            };
            let shown = dest.display().to_string();
            // The window's index is not Send; this one reads the same file.
            let result = cx
                .background_spawn(async move {
                    let index = Index::open(&vault)?;
                    github::export(&vault, &index, &dest, style)
                })
                .await;
            let _ = this.update_in(cx, |_, window, cx| match result {
                Ok(report) => {
                    let mut message = format!(
                        "Exported {} notes and {} files to {shown}",
                        report.notes, report.files
                    );
                    if report.unlinked.is_empty() {
                        return window.push_notification(Notification::info(message), cx);
                    }
                    message += &format!(
                        ". {} links match no single note and are left as text:",
                        report.unlinked.len()
                    );
                    for u in report.unlinked.iter().take(5) {
                        message += &format!("\n{}: {}", u.id, u.link);
                    }
                    window.push_notification(Notification::warning(message), cx);
                }
                Err(e) => notify_error(window, cx, e.to_string()),
            });
        })
        .detach();
    }

    /// The status bar's export state and its "Cancel" button.
    pub(super) fn export_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let exporting = self.exporting.as_ref()?;
        let cancel = exporting.cancel.clone();
        Some(
            h_flex()
                .gap_1()
                .child(
                    Button::new("export-state")
                        .ghost()
                        .xsmall()
                        .loading(true)
                        .label(exporting.label.clone()),
                )
                .child(
                    Button::new("export-cancel")
                        .xsmall()
                        .label("Cancel")
                        .on_click(
                            cx.listener(move |_, _, _, _| cancel.store(true, Ordering::Relaxed)),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{OsString, PathBuf, Vault, out_dir};

    #[test]
    fn katib_out_names_the_export_folder_else_the_vault_keeps_it() {
        let root = std::env::temp_dir().join(format!("katib-test-out-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let vault = Vault::open(&root).unwrap();
        let out = |var: Option<&str>| out_dir(&vault, var.map(OsString::from)).unwrap();
        assert_eq!(out(None), root.join(".katib/out"));
        assert_eq!(out(Some("")), root.join(".katib/out"));
        assert_eq!(out(Some("/x/build/out")), PathBuf::from("/x/build/out"));
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(out(Some("build/out")), cwd.join("build/out"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
