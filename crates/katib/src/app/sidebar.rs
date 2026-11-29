//! The sidebar's buttons over the note tree: new note and folder, sort order, auto-reveal of the
//! open note, collapse all, and leaving a hoist; the open note's breadcrumb trail; and the menu
//! on its empty space. Hoisting a folder shows only its contents in the tree.

use super::*;
use gpui_kit::assets::IconName as Extra;
use gpui_kit::component::{
    Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
};

/// The order of notes within each folder. Folders come first, by name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Sort {
    #[default]
    TitleAz,
    TitleZa,
    ModifiedNew,
    ModifiedOld,
}

impl Sort {
    const ALL: [(Sort, &'static str); 4] = [
        (Sort::TitleAz, "Title (A to Z)"),
        (Sort::TitleZa, "Title (Z to A)"),
        (Sort::ModifiedNew, "Modified (new to old)"),
        (Sort::ModifiedOld, "Modified (old to new)"),
    ];

    /// Whether an edit can move a note, so the tree is rebuilt after each index sync.
    pub(super) fn by_modified(self) -> bool {
        matches!(self, Sort::ModifiedNew | Sort::ModifiedOld)
    }
}

impl Katib {
    /// The tree's items in the chosen order, with modified times from `index` when it needs them;
    /// only the hoisted folder's contents while one is hoisted.
    pub(super) fn tree_items(&self, index: &Index) -> Vec<TreeItem> {
        let modified: HashMap<String, i64> = if self.sort.by_modified() {
            let recent = index.recent(self.notes.len()).unwrap_or_default();
            recent.into_iter().map(|r| (r.id, r.modified)).collect()
        } else {
            HashMap::new()
        };
        let items = build_tree(
            &self.notes,
            &self.pages,
            &self.expanded,
            self.sort,
            &modified,
        );
        match &self.hoist {
            Some(dir) => subtree(items, dir),
            None => items,
        }
    }

    /// Show folder `dir` alone in the tree, or with `None` the whole vault.
    pub(super) fn hoist(&mut self, dir: Option<String>, cx: &mut Context<Self>) {
        self.hoist = dir;
        self.revealed = None;
        self.rebuild_tree(cx);
    }

    /// Ask for a new note, in the hoisted folder if there is one.
    fn new_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.hoist.clone() {
            Some(dir) => self.prompt_new_in(&dir, window, cx),
            None => self.prompt_name(manage::Naming::Create, window, cx),
        }
    }

    /// Ask for a new folder, in the hoisted folder if there is one.
    fn new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.hoist.clone() {
            Some(dir) => self.prompt_folder_in(&dir, window, cx),
            None => self.prompt_name(manage::Naming::CreateFolder, window, cx),
        }
    }

    fn rebuild_tree(&mut self, cx: &mut Context<Self>) {
        let items = self.tree_items(&self.index.borrow());
        self.tree.update(cx, |t, cx| t.set_items(items, cx));
        self.refresh(cx);
    }

    fn set_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        self.sort = sort;
        self.rebuild_tree(cx);
    }

    fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.expanded.clear();
        self.rebuild_tree(cx);
    }

    /// Turn auto-reveal on or off; on, it reveals the open note at once.
    fn toggle_reveal(&mut self, cx: &mut Context<Self>) {
        self.reveal = !self.reveal;
        self.revealed = None;
        self.refresh(cx);
    }

    /// With auto-reveal on, open the folders above tree row `item` and scroll to it, once per
    /// note opened: revealing on every refresh would fight the user scrolling the tree.
    pub(super) fn reveal(&mut self, item: Option<&TreeItem>, cx: &mut Context<Self>) {
        let Some(item) = item.filter(|_| self.reveal) else {
            return;
        };
        if self.revealed.as_ref() != Some(&item.id) {
            self.revealed = Some(item.id.clone());
            let id = item.id.clone();
            self.tree
                .update(cx, |t, cx| t.reveal_item(&id, ScrollStrategy::Nearest, cx));
        }
    }

    pub(super) fn sidebar_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let sort = self.sort;
        let button = |id: &'static str, icon: Extra, tip: &'static str| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(Icon::new(icon))
                .tooltip(tip)
        };
        h_flex()
            .px_1()
            .py_0p5()
            .gap_0p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                button("side-new-note", Extra::FilePlus, "New note")
                    .on_click(cx.listener(|this, _, w, cx| this.new_note(w, cx))),
            )
            .child(
                button("side-new-folder", Extra::FolderPlus, "New folder")
                    .on_click(cx.listener(|this, _, w, cx| this.new_folder(w, cx))),
            )
            .child(
                button("side-sort", Extra::ArrowUpDown, "Change sort order").dropdown_menu(
                    move |menu, _, _| {
                        Sort::ALL.iter().fold(menu, |menu, &(choice, label)| {
                            let view = view.clone();
                            menu.item(PopupMenuItem::new(label).checked(choice == sort).on_click(
                                move |_, _, cx| {
                                    view.update(cx, |this, cx| this.set_sort(choice, cx))
                                },
                            ))
                        })
                    },
                ),
            )
            .child(
                button(
                    "side-reveal",
                    Extra::LocateFixed,
                    "Auto-reveal the open note",
                )
                .selected(self.reveal)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_reveal(cx))),
            )
            .child(
                button("side-collapse", Extra::ChevronsDownUp, "Collapse all")
                    .on_click(cx.listener(|this, _, _, cx| this.collapse_all(cx))),
            )
            .when(self.hoist.is_some(), |row| {
                row.child(
                    button("side-unhoist", Extra::ArrowUpToLine, "Unhoist")
                        .on_click(cx.listener(|this, _, _, cx| this.hoist(None, cx))),
                )
            })
    }

    /// The open note's path as links: the vault shows the whole tree, a folder hoists it, and the
    /// note's title ends the trail. The hoisted folder's crumb is selected. Nothing while no note
    /// is open.
    pub(super) fn breadcrumbs(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let pane = self.pane()?;
        let title = self.tab_title_of(pane, cx);
        let id = pane.read(cx).entry.id.clone();
        let vault = self
            .vault
            .root()
            .file_name()
            .map_or("Vault".into(), |n| n.to_string_lossy().into_owned());
        let hoist = self.hoist.as_deref();
        let crumb =
            |id: usize, label: String| Button::new(("crumb", id)).ghost().xsmall().label(label);
        let slash = || div().text_color(cx.theme().muted_foreground).child("/");
        let mut row = h_flex()
            .flex_wrap()
            .items_center()
            .px_2()
            .py_0p5()
            .gap_0p5()
            .text_xs()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                crumb(0, vault)
                    .tooltip("Show the whole vault")
                    .on_click(cx.listener(|this, _, _, cx| this.hoist(None, cx))),
            );
        let dirs = id.rsplit_once('/').map(|(dir, _)| crumbs(dir));
        for (ix, (name, path)) in dirs.unwrap_or_default().into_iter().enumerate() {
            let target = path.to_owned();
            row = row.child(slash()).child(
                crumb(ix + 1, name.to_owned())
                    .selected(hoist == Some(path))
                    .tooltip("Hoist this folder")
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.hoist(Some(target.clone()), cx)),
                    ),
            );
        }
        Some(row.child(slash()).child(div().px_1().child(title)))
    }

    /// Add "Unhoist" to sidebar menu `menu` while a folder is `hoisted`.
    pub(super) fn unhoist_item(view: &Entity<Katib>, hoisted: bool, menu: PopupMenu) -> PopupMenu {
        if !hoisted {
            return menu;
        }
        let view = view.clone();
        menu.separator().item(
            PopupMenuItem::new("Unhoist")
                .on_click(move |_, _, cx| view.update(cx, |this, cx| this.hoist(None, cx))),
        )
    }

    /// Wrap `tree` so a right-click on the sidebar's empty space offers a new note or folder.
    /// A row's own menu stops the click first.
    pub(super) fn sidebar_space(&self, tree: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity();
        let hoisted = self.hoist.is_some();
        div()
            .id("sidebar-space")
            .flex_1()
            .min_h_0()
            .child(tree)
            .context_menu(move |menu: PopupMenu, _, _| {
                let item =
                    |label: &'static str, f: fn(&mut Katib, &mut Window, &mut Context<Katib>)| {
                        let view = view.clone();
                        PopupMenuItem::new(label).on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| f(this, window, cx))
                        })
                    };
                let menu = menu
                    .item(item("New note...", Katib::new_note))
                    .item(item("New folder...", Katib::new_folder));
                Katib::unhoist_item(&view, hoisted, menu)
            })
            .into_any_element()
    }
}

/// The rows inside folder `dir`, taken from the vault's rows `items`; none if `dir` is gone.
fn subtree(mut items: Vec<TreeItem>, dir: &str) -> Vec<TreeItem> {
    for (_, path) in crumbs(dir) {
        let key = format!("dir:{path}");
        match items.into_iter().find(|i| i.id.as_ref() == key) {
            Some(folder) => items = folder.children,
            None => return Vec::new(),
        }
    }
    items
}

/// Each folder on path `dir`, top first, as (name, path from the vault root).
fn crumbs(dir: &str) -> Vec<(&str, &str)> {
    let mut start = 0;
    let ends = dir.match_indices('/').map(|(i, _)| i).chain([dir.len()]);
    ends.map(|end| {
        let crumb = (&dir[start..end], &dir[..end]);
        start = end + 1;
        crumb
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::{HashMap, HashSet, NoteRow, Sort, build_tree, crumbs, subtree};

    #[test]
    fn crumbs_name_each_folder_on_the_path() {
        assert_eq!(crumbs("a"), [("a", "a")]);
        assert_eq!(crumbs("a/b/c"), [("a", "a"), ("b", "a/b"), ("c", "a/b/c")]);
    }

    #[test]
    fn a_hoisted_folder_shows_only_its_contents() {
        let notes = ["a/b/n", "a/m", "a/b/c/o", "z"].map(|id| NoteRow {
            id: id.into(),
            title: id.into(),
        });
        let items = || {
            build_tree(
                &notes,
                &HashMap::new(),
                &HashSet::new(),
                Sort::default(),
                &HashMap::new(),
            )
        };
        let ids = |items: Vec<_>| {
            items
                .iter()
                .map(|i: &super::TreeItem| i.id.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(subtree(items(), "a")), ["dir:a/b", "note:a/m"]);
        assert_eq!(ids(subtree(items(), "a/b")), ["dir:a/b/c", "note:a/b/n"]);
        assert!(subtree(items(), "a/x").is_empty());
    }
}
