//! katib: a desktop notes app over a folder of markdown files.

mod agent;
mod app;
mod appearance;
mod complete;
mod compute;
mod pane;
mod vaults;

/// A temporary directory path unique to this process and call.
#[cfg(test)]
fn test_dir(name: &str) -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("katib-test-{name}-{}-{n}", std::process::id()))
}

use std::borrow::Cow;

use std::{env, ffi::OsString, path::PathBuf, process};

use gpui_kit::*;
use katib_core::{Index, Vault, github};

const USAGE: &str = "usage: katib [vault directory]
       katib export [--wiki] <vault directory> <destination>
       katib mcp <vault directory>
       katib lsp [vault directory]";

fn main() {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    if args.len() > 1 && args[0] == "export" {
        export(&args[1..]);
    }
    if args.len() == 2 && args[0] == "mcp" {
        mcp(&args[1]);
    }
    if matches!(args.len(), 1 | 2) && args[0] == "lsp" {
        lsp(args.get(1));
    }
    let named = match args.as_slice() {
        [] => None,
        [root] => Some(PathBuf::from(root)),
        _ => fail(USAGE),
    };
    application().with_assets(AppAssets).run(move |cx| {
        init(cx);
        appearance::init(cx);
        katib_editor::init(cx);
        app::bind_keys(cx);
        app::set_menus(cx);
        // Closing the last window ends the app. Each window saves on close.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        // A vault named on the command line must open; the remembered one may have gone bad.
        match named {
            Some(root) => vaults::open(&root, cx).unwrap_or_else(|e| fail(e)),
            None => match vaults::last().map(|root| vaults::open(&root, cx)) {
                Some(Ok(())) => {}
                Some(Err(e)) => {
                    eprintln!("katib: the last vault: {e}");
                    pick_first(cx);
                }
                None => pick_first(cx),
            },
        }
        cx.activate(true);
    });
}

// Icons beyond gpui-kit's default set, which lacks these. Only those named are embedded.
assets::icon_assets!(
    ExtraIcons,
    [
        FilePlus,
        FolderPlus,
        ArrowUpDown,
        LocateFixed,
        ChevronsDownUp,
        ArrowUpToLine
    ]
);

/// gpui-kit's assets, and the extra icons.
struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

/// With no vault to open, ask for one; quit if none is chosen.
fn pick_first(cx: &mut App) {
    let picked = vaults::pick(cx);
    cx.spawn(async move |cx| {
        let opened = match picked.await {
            Some(root) => cx.update(|cx| vaults::open(&root, cx)),
            None => Err(format!("no vault chosen\n{USAGE}")),
        };
        if let Err(e) = opened {
            eprintln!("katib: {e}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

/// `katib mcp <vault>`: the agent's vault tools and `run_workflow` for an outside agent, over
/// stdio.
fn mcp(root: &OsString) -> ! {
    let vault = Vault::open(root).unwrap_or_else(|e| fail(e));
    let tools =
        katib_agent::workflow::McpTools::open(vault).unwrap_or_else(|e| fail(format!("{e:#}")));
    let (stdin, stdout) = (std::io::stdin().lock(), std::io::stdout().lock());
    katib_agent::mcp::serve(&tools, stdin, stdout).unwrap_or_else(|e| fail(format!("{e:#}")));
    process::exit(0);
}

/// `katib lsp [vault]`: a language server for other editors, over stdio. Without a vault, the
/// workspace the editor opens.
fn lsp(root: Option<&OsString>) -> ! {
    let (stdin, stdout) = (std::io::stdin().lock(), std::io::stdout().lock());
    katib_lsp::serve(root.map(PathBuf::from), stdin, stdout)
        .unwrap_or_else(|e| fail(format!("{e:#}")));
    process::exit(0);
}

/// `katib export [--wiki] <vault> <dest>`: a copy GitHub renders, links intact.
fn export(args: &[OsString]) -> ! {
    let (style, rest) = match args.split_first() {
        Some((flag, rest)) if flag == "--wiki" => (github::Style::Wiki, rest),
        _ => (github::Style::Repository, args),
    };
    let [root, dest] = rest else {
        fail(USAGE);
    };
    let vault = Vault::open(root).unwrap_or_else(|e| fail(e));
    let mut index = Index::open(&vault).unwrap_or_else(|e| fail(e));
    index.sync(&vault).unwrap_or_else(|e| fail(e));
    let report = github::export(&vault, &index, dest.as_ref(), style).unwrap_or_else(|e| fail(e));
    for u in &report.unlinked {
        eprintln!("{}: no single note for {}", u.id, u.link);
    }
    println!(
        "Exported {} notes and {} files to {}",
        report.notes,
        report.files,
        PathBuf::from(dest).display()
    );
    process::exit(0);
}

fn fail(e: impl std::fmt::Display) -> ! {
    eprintln!("katib: {e}");
    process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::AppAssets;
    use gpui_kit::{AssetSource as _, assets::IconName};

    #[test]
    fn the_sidebar_icons_load() {
        use IconName::*;
        // A missing icon draws as nothing, so a button would show blank.
        for icon in [
            FilePlus,
            FolderPlus,
            ArrowUpDown,
            LocateFixed,
            ChevronsDownUp,
            ArrowUpToLine,
            Bot,
        ] {
            let bytes = AppAssets.load(icon.path().as_ref()).unwrap();
            assert!(bytes.is_some_and(|b| !b.is_empty()), "{icon:?}");
        }
    }
}
