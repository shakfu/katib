//! The sidebar's buttons over the note tree: new note and folder, sort order, auto-reveal of the
//! open note, collapse all; and the menu on its empty space.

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
    /// The tree's items in the chosen order, with modified times from `index` when it needs them.
    pub(super) fn tree_items(&self, index: &Index) -> Vec<TreeItem> {
        let modified: HashMap<String, i64> = if self.sort.by_modified() {
            let recent = index.recent(self.notes.len()).unwrap_or_default();
            recent.into_iter().map(|r| (r.id, r.modified)).collect()
        } else {
            HashMap::new()
        };
        build_tree(
            &self.notes,
            &self.pages,
            &self.expanded,
            self.sort,
            &modified,
        )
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
                button("side-new-note", Extra::FilePlus, "New note").on_click(
                    cx.listener(|this, _, w, cx| this.prompt_name(manage::Naming::Create, w, cx)),
                ),
            )
            .child(
                button("side-new-folder", Extra::FolderPlus, "New folder").on_click(cx.listener(
                    |this, _, w, cx| this.prompt_name(manage::Naming::CreateFolder, w, cx),
                )),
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
    }

    /// Wrap `tree` so a right-click on the sidebar's empty space offers a new note or folder.
    /// A row's own menu stops the click first.
    pub(super) fn sidebar_space(&self, tree: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity();
        div()
            .id("sidebar-space")
            .flex_1()
            .min_h_0()
            .child(tree)
            .context_menu(move |menu: PopupMenu, _, _| {
                let item = |label: &'static str, naming: fn() -> manage::Naming| {
                    let view = view.clone();
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| this.prompt_name(naming(), window, cx))
                    })
                };
                menu.item(item("New note...", || manage::Naming::Create))
                    .item(item("New folder...", || manage::Naming::CreateFolder))
            })
            .into_any_element()
    }
}
