//! Which vault a window shows: the one named on the command line, else the last one opened on
//! this machine, else one picked in a folder dialog. One window per vault.

use std::{
    fs,
    path::{Path, PathBuf},
};

use gpui_kit::*;
use katib_agent::machine;
use katib_core::{Index, Vault};

use crate::app;

/// In the machine's config folder (design.md section 2): which vault a machine opens is not the
/// vault's business, and a path from one machine means nothing on another.
const LAST: &str = "last-vault";

/// The vault this machine opened last, if it is still a folder.
pub fn last() -> Option<PathBuf> {
    last_in(&machine::config_dir()?)
}

fn last_in(dir: &Path) -> Option<PathBuf> {
    let path = PathBuf::from(fs::read_to_string(dir.join(LAST)).ok()?.trim_end());
    path.is_dir().then_some(path)
}

/// Record `root` as the vault to open next time. Best effort: failing costs only a picker.
fn remember(root: &Path) {
    if let Some(dir) = machine::config_dir() {
        remember_in(&dir, root);
    }
}

fn remember_in(dir: &Path, root: &Path) {
    let Ok(root) = std::path::absolute(root) else {
        return;
    };
    // A path that is not UTF-8 is not remembered, rather than remembered wrong.
    let Some(root) = root.to_str() else { return };
    let _ = fs::create_dir_all(dir).and_then(|()| fs::write(dir.join(LAST), root));
}

/// Open a window on the vault at `root`, and remember it.
pub fn open(root: &Path, cx: &mut App) -> Result<(), String> {
    let vault = Vault::open(root).map_err(|e| e.to_string())?;
    let index = Index::open(&vault).map_err(|e| e.to_string())?;
    remember(vault.root());
    let window_bounds = Some(WindowBounds::centered(None, size(px(1100.), px(760.)), cx));
    // The window draws its title bar, holding the toolbar (and, off macOS, the menus). On Linux
    // that needs client-side decorations, or the compositor adds a title bar of its own.
    let options = WindowOptions {
        window_bounds,
        window_decorations: cfg!(target_os = "linux").then_some(WindowDecorations::Client),
        ..component::TitleBar::window_options()
    };
    let opening = open_window(options, cx, move |window, cx| {
        cx.new(|cx| app::Katib::new(vault, index, window, cx))
    });
    // The window opens asynchronously; with none open, a failure ends the app.
    cx.spawn(async move |cx| {
        if let Err(e) = opening.await {
            eprintln!("katib: cannot open the window: {e}");
            cx.update(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            });
        }
    })
    .detach();
    Ok(())
}

/// Ask for a vault folder. `None` if the dialog was cancelled or could not be shown.
pub fn pick(cx: &mut App) -> impl Future<Output = Option<PathBuf>> + 'static {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Open vault".into()),
    });
    async move { picked.await.ok()?.ok()??.pop() }
}

/// Whether `a` and `b` name the same folder.
pub fn same(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

#[cfg(test)]
mod tests {
    use super::{last_in, remember_in};

    #[test]
    fn the_last_vault_is_remembered_while_it_exists() {
        let base = crate::test_dir("vaults");
        let (config, vault) = (base.join("config"), base.join("vault"));
        std::fs::create_dir_all(&vault).unwrap();
        assert_eq!(last_in(&config), None);
        remember_in(&config, &vault);
        assert_eq!(last_in(&config), Some(std::path::absolute(&vault).unwrap()));
        // A vault that is gone opens the picker instead.
        std::fs::remove_dir(&vault).unwrap();
        assert_eq!(last_in(&config), None);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
