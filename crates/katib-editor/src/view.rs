//! The live preview view: renders a [`Projection`] through gpui-kit's
//! `editor_host`, and draws the caret and selection from the leaf geometry.

use std::{
    cell::Cell,
    collections::HashMap,
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{
    base::text::{
        MarkdownExtensions,
        editor_host::{FlowPosition, LeafGeometry, RenderContext, collect_leaf_geometry},
    },
    component::{
        ActiveTheme as _, Disableable as _, IconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Escape, Input, InputEvent, InputState},
        label::Label,
        menu::ContextMenuExt as _,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

use katib_core::{
    Link, Suggestion,
    complete::{completion_edit, wiki_query},
    md,
};

use crate::{
    Document, Projection,
    project::{CALLOUTS, COMMENT, HIDDEN, WORKFLOW},
    reproject,
};

/// How blocks draw: a link click only places the caret, and callouts are boxes.
fn render_context(cx: &App) -> RenderContext {
    let mut callouts = MarkdownExtensions::default();
    for kind in CALLOUTS {
        callouts = callouts
            .block_surface(format!("callout-{kind}"), move |_, cx| {
                callout(kind, true, cx)
            })
            .block_surface(format!("callout-{kind}-titled"), move |_, cx| {
                callout(kind, false, cx)
            })
            .block_surface(format!("callout-{kind}-minimal"), move |_, cx| {
                v_flex()
                    .gap_1()
                    .px_3()
                    .py_1()
                    .border_l_4()
                    .border_color(callout_color(kind, cx))
            })
            .block_surface(format!("callout-{kind}-title"), move |_, cx| {
                div()
                    .text_color(callout_color(kind, cx))
                    .font_weight(FontWeight::SEMIBOLD)
            });
    }
    callouts = callouts
        .block_surface(COMMENT, |_, cx| {
            div().text_color(cx.theme().muted_foreground)
        })
        .block_surface(WORKFLOW, |_, cx| {
            v_flex()
                .gap_1()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(cx.theme().muted)
                .text_color(cx.theme().muted_foreground)
        })
        .block_surface(HIDDEN, |_, cx| {
            v_flex()
                .gap_1()
                .px_3()
                .border_l_2()
                .border_color(cx.theme().border)
                .text_color(cx.theme().muted_foreground)
        });
    RenderContext::from_app(cx)
        .on_link_click(|_, _, _, _| {})
        .with_markdown_extensions(Arc::new(callouts))
}

/// A callout of `kind` (`note`, ...), with the kind as its title unless it has its own.
fn callout(kind: &'static str, title: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let color = callout_color(kind, cx);
    let name = kind[..1].to_ascii_uppercase() + &kind[1..];
    v_flex()
        .gap_1()
        .px_3()
        .py_2()
        .border_l_4()
        .border_color(color)
        .bg(color.opacity(0.08))
        .rounded(theme.radius)
        .when(title, |d| {
            d.child(
                Label::new(name)
                    .text_color(color)
                    .font_weight(FontWeight::SEMIBOLD),
            )
        })
}

fn callout_color(kind: &str, cx: &App) -> Hsla {
    let theme = cx.theme();
    match kind {
        "note" => theme.info,
        "tip" => theme.success,
        "important" => theme.danger,
        _ => theme.warning,
    }
}

const CONTEXT: &str = "KatibEditor";

actions!(
    katib_editor,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        Home,
        End,
        SelectHome,
        SelectEnd,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        DeleteWordBack,
        DeleteWordForward,
        DocStart,
        DocEnd,
        SelectDocStart,
        SelectDocEnd,
        PageUp,
        PageDown,
        SelectPageUp,
        SelectPageDown,
        OpenFind,
        Enter,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        AcceptCompletion,
        Dismiss,
        FixAtCaret,
        FixAll,
    ]
);

/// Notes to offer for the wiki reference typed so far.
pub type Completer = Rc<dyn Fn(&str) -> Vec<Suggestion>>;

/// The open completion menu.
struct Completion {
    /// Just after the `[[`.
    start: usize,
    items: Vec<Suggestion>,
    selected: usize,
}

/// The open find bar.
struct Find {
    input: Entity<InputState>,
    matches: Vec<Range<usize>>,
    /// The match selected in the text.
    current: Option<usize>,
    _events: Subscription,
}

/// What the editor reports to its owner.
#[derive(Clone, Debug)]
pub enum EditorEvent {
    /// The text changed.
    Changed,
    /// A link was cmd-clicked (ctrl-clicked off macOS).
    OpenLink(Link),
    /// An image was pasted: its bytes and a file extension for its format.
    PasteImage(Vec<u8>, &'static str),
    /// Files were pasted (copied in a file manager).
    PasteFiles(Vec<std::path::PathBuf>),
    /// A code cell's output was clicked: the cell's first byte. The caret did not move.
    OutputClicked(usize),
}

/// The font for note text, set by the app. Unset parts inherit the window's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NoteFont {
    pub family: Option<SharedString>,
    pub size: Option<Pixels>,
}

impl Global for NoteFont {}

/// Edits further apart than this are separate undo steps.
const UNDO_PAUSE: Duration = Duration::from_secs(1);

/// Bind the editor's keys. Call once, after `gpui_kit::init`.
pub fn init(cx: &mut App) {
    let c = Some(CONTEXT);
    // Each platform's own text keys: alt moves by word on macOS, ctrl elsewhere.
    #[cfg(target_os = "macos")]
    let platform = [
        KeyBinding::new("cmd-left", Home, c),
        KeyBinding::new("cmd-right", End, c),
        KeyBinding::new("cmd-shift-left", SelectHome, c),
        KeyBinding::new("cmd-shift-right", SelectEnd, c),
        KeyBinding::new("alt-left", WordLeft, c),
        KeyBinding::new("alt-right", WordRight, c),
        KeyBinding::new("alt-shift-left", SelectWordLeft, c),
        KeyBinding::new("alt-shift-right", SelectWordRight, c),
        KeyBinding::new("alt-backspace", DeleteWordBack, c),
        KeyBinding::new("alt-delete", DeleteWordForward, c),
        KeyBinding::new("cmd-up", DocStart, c),
        KeyBinding::new("cmd-down", DocEnd, c),
        KeyBinding::new("cmd-shift-up", SelectDocStart, c),
        KeyBinding::new("cmd-shift-down", SelectDocEnd, c),
        KeyBinding::new("cmd-f", OpenFind, c),
        KeyBinding::new("cmd-.", FixAtCaret, c),
        KeyBinding::new("cmd-a", SelectAll, c),
        KeyBinding::new("cmd-c", Copy, c),
        KeyBinding::new("cmd-x", Cut, c),
        KeyBinding::new("cmd-v", Paste, c),
        KeyBinding::new("cmd-z", Undo, c),
        KeyBinding::new("cmd-shift-z", Redo, c),
    ];
    #[cfg(not(target_os = "macos"))]
    let platform = [
        KeyBinding::new("home", Home, c),
        KeyBinding::new("end", End, c),
        KeyBinding::new("shift-home", SelectHome, c),
        KeyBinding::new("shift-end", SelectEnd, c),
        KeyBinding::new("ctrl-left", WordLeft, c),
        KeyBinding::new("ctrl-right", WordRight, c),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, c),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, c),
        KeyBinding::new("ctrl-backspace", DeleteWordBack, c),
        KeyBinding::new("ctrl-delete", DeleteWordForward, c),
        KeyBinding::new("ctrl-home", DocStart, c),
        KeyBinding::new("ctrl-end", DocEnd, c),
        KeyBinding::new("ctrl-shift-home", SelectDocStart, c),
        KeyBinding::new("ctrl-shift-end", SelectDocEnd, c),
        KeyBinding::new("ctrl-f", OpenFind, c),
        KeyBinding::new("ctrl-a", SelectAll, c),
        KeyBinding::new("ctrl-c", Copy, c),
        KeyBinding::new("ctrl-x", Cut, c),
        KeyBinding::new("ctrl-v", Paste, c),
        KeyBinding::new("ctrl-z", Undo, c),
        KeyBinding::new("ctrl-shift-z", Redo, c),
        KeyBinding::new("ctrl-.", FixAtCaret, c),
    ];
    cx.bind_keys(platform);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("up", Up, c),
        KeyBinding::new("down", Down, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("shift-up", SelectUp, c),
        KeyBinding::new("shift-down", SelectDown, c),
        KeyBinding::new("enter", Enter, c),
        KeyBinding::new("tab", AcceptCompletion, c),
        KeyBinding::new("escape", Dismiss, c),
        KeyBinding::new("pageup", PageUp, c),
        KeyBinding::new("pagedown", PageDown, c),
        KeyBinding::new("shift-pageup", SelectPageUp, c),
        KeyBinding::new("shift-pagedown", SelectPageDown, c),
    ]);
}

#[derive(Default)]
struct Timing {
    project: Duration,
    frame: Duration,
    worst_frame: Duration,
    started: Option<Instant>,
}

pub struct LiveEditor {
    focus: FocusHandle,
    doc: Document,
    projection: Projection,
    /// The text and caret `projection` was made from.
    projected: Option<(String, Option<usize>)>,
    /// Code cell outputs from the compute service.
    record: Option<Rc<katib_core::compute::Record>>,
    /// From the last prepaint; window coordinates.
    geometry: HashMap<u64, LeafGeometry>,
    /// The x a vertical move aims for, kept across consecutive vertical moves.
    goal_x: Option<Pixels>,
    selecting: bool,
    /// Where the last single click landed. A double-click selects the word there: the first
    /// click may have turned its block raw, moving the text under the pointer.
    click_at: Option<usize>,
    context: RenderContext,
    timing: Timing,
    scroll: ScrollHandle,
    /// Scroll the caret into view on the next frame.
    autoscroll: bool,
    last_edit: Option<Instant>,
    completer: Option<Completer>,
    completion: Option<Completion>,
    find: Option<Find>,
    /// The owner's commands, after cut, copy and paste in the right-click menu.
    menu_actions: Rc<Vec<MenuAction>>,
    /// The caret from the last prepaint, in window coordinates; anchors the menu.
    caret: Option<Bounds<Pixels>>,
    /// The q2 issue under the pointer, and where the pointer entered it.
    hover: Option<(md::Issue, Point<Pixels>)>,
    /// The hover message's bounds from its last prepaint: the pointer may move into it.
    hover_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    _subscriptions: Vec<Subscription>,
}

impl LiveEditor {
    pub fn new(text: impl Into<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        // Redraw on focus changes: the caret's block shows its markdown only while focused.
        let subscriptions = vec![
            cx.on_focus(&focus, window, |_, _, cx| cx.notify()),
            cx.on_blur(&focus, window, |this, _, cx| {
                this.completion = None;
                cx.notify();
            }),
        ];
        Self {
            focus,
            _subscriptions: subscriptions,
            doc: Document::new(text),
            projection: Projection::default(),
            projected: None,
            record: None,
            geometry: HashMap::new(),
            goal_x: None,
            selecting: false,
            click_at: None,
            // Clicking a link in the editor places the caret; it does not open the link.
            context: render_context(cx),
            timing: Timing::default(),
            scroll: ScrollHandle::new(),
            autoscroll: true,
            last_edit: None,
            completer: None,
            completion: None,
            find: None,
            menu_actions: Rc::default(),
            caret: None,
            hover: None,
            hover_bounds: Rc::default(),
        }
    }

    /// Offer notes while a wiki link is typed.
    pub fn set_completer(&mut self, completer: Completer) {
        self.completer = Some(completer);
    }

    /// Open, refresh or close the menu for the reference at the caret.
    fn update_completion(&mut self) {
        let head = self.doc.head();
        let query = self
            .doc
            .selection()
            .is_empty()
            .then(|| wiki_query(self.doc.text(), head))
            .flatten();
        self.completion = match (query, &self.completer) {
            (Some((start, query)), Some(complete)) => {
                let items = complete(query);
                let selected = match &self.completion {
                    Some(c) if c.start == start => c.selected.min(items.len().saturating_sub(1)),
                    _ => 0,
                };
                (!items.is_empty()).then_some(Completion {
                    start,
                    items,
                    selected,
                })
            }
            _ => None,
        };
    }

    /// Write the chosen note's reference and close the link.
    fn accept_completion(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.completion.take() else {
            return;
        };
        let Some(item) = c.items.get(ix) else {
            return;
        };
        let (range, text) =
            completion_edit(self.doc.text(), c.start, self.doc.head(), &item.reference);
        self.doc.seal();
        self.edit(|d| d.replace(Some(range), &text), window, cx);
        self.doc.seal();
        self.completion = None;
    }

    /// Move the menu's selection; `false` when no menu is open.
    fn select_completion(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(c) = &mut self.completion else {
            return false;
        };
        let n = c.items.len() as isize;
        c.selected = (c.selected as isize + delta).rem_euclid(n) as usize;
        cx.notify();
        true
    }

    fn completion_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = self.completion.as_ref()?;
        let caret = self.caret?;
        let theme = cx.theme();
        let rows = c.items.iter().enumerate().map(|(ix, item)| {
            let selected = ix == c.selected;
            v_flex()
                .id(("completion", ix))
                .px_2()
                .py_1()
                .rounded(theme.radius)
                .cursor_pointer()
                .when(selected, |d| {
                    d.bg(theme.accent).text_color(theme.accent_foreground)
                })
                .child(div().text_sm().child(item.name.clone()))
                .when(item.id != item.name, |d| {
                    d.child(
                        div()
                            .text_xs()
                            .when(!selected, |d| d.text_color(theme.muted_foreground))
                            .child(item.id.clone()),
                    )
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        // The editor under the menu must not move the caret too.
                        cx.stop_propagation();
                        this.accept_completion(ix, window, cx);
                    }),
                )
        });
        let menu = v_flex()
            .id("completion-menu")
            .w(px(320.))
            .max_h(px(260.))
            .overflow_y_scroll()
            .p_1()
            .gap_0p5()
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .shadow_md()
            .children(rows);
        Some(
            deferred(
                anchored()
                    .position(point(caret.left(), caret.bottom() + px(4.)))
                    .child(menu),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    pub fn text(&self) -> &str {
        self.doc.text()
    }

    /// The selected byte range; empty at the caret.
    pub fn selection(&self) -> Range<usize> {
        self.doc.selection()
    }

    /// Add the owner's commands to the right-click menu. They are dispatched from the editor,
    /// so the owner's handlers above it receive them.
    pub fn set_menu_actions(&mut self, actions: Vec<MenuAction>) {
        self.menu_actions = Rc::new(actions);
    }

    /// The caret's byte offset.
    pub fn head(&self) -> usize {
        self.doc.head()
    }

    /// Replace the text (a reload or a mode switch); clears undo history.
    pub fn set_text(&mut self, text: impl Into<String>, head: usize, cx: &mut Context<Self>) {
        self.doc.set_text(text, head);
        self.autoscroll = true;
        cx.notify();
    }

    /// Replace the text as one undoable edit (a switch back from raw mode).
    pub fn replace_all(&mut self, text: &str, head: usize, cx: &mut Context<Self>) {
        self.doc.replace_all(text, head);
        self.autoscroll = true;
        cx.notify();
    }

    /// Put the caret at `offset` and scroll to it.
    pub fn move_caret(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.doc.move_to(offset, false);
        self.doc.seal();
        self.goal_x = None;
        self.autoscroll = true;
        cx.notify();
    }

    /// Draw this note's local images: paths resolve from note `id`'s folder in
    /// the vault at `root`, and never outside it.
    pub fn set_note(&mut self, root: std::path::PathBuf, id: String, cx: &mut Context<Self>) {
        self.context = render_context(cx).with_image_source(move |uri| {
            let path = katib_core::paths::relative_path(&id, uri.as_ref()).map_or_else(
                || root.join(".katib/outside-the-vault"),
                |rel| root.join(rel),
            );
            path.into()
        });
        cx.notify();
    }

    /// Draw code cells with the outputs in `record`.
    pub fn set_record(
        &mut self,
        record: Option<Rc<katib_core::compute::Record>>,
        cx: &mut Context<Self>,
    ) {
        self.record = record;
        self.projected = None;
        cx.notify();
    }

    /// Insert `text` at the caret, replacing the selection, as one undo step.
    pub fn insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.doc.seal();
        self.edit(|d| d.replace(None, text), window, cx);
        self.doc.seal();
    }

    /// Frame timing, for the spike window's status line.
    pub fn stats(&self) -> String {
        let ms = |d: Duration| d.as_secs_f64() * 1000.;
        format!(
            "{} bytes, {} leaves | project {:.2} ms | frame {:.2} ms, worst {:.2} ms",
            self.doc.text().len(),
            self.projection.leaves.len(),
            ms(self.timing.project),
            ms(self.timing.frame),
            ms(self.timing.worst_frame),
        )
    }

    /// Run one edit. A pause since the last edit starts a new undo step.
    fn edit(&mut self, f: impl FnOnce(&mut Document), window: &mut Window, cx: &mut Context<Self>) {
        if self.last_edit.is_none_or(|t| t.elapsed() > UNDO_PAUSE) {
            self.doc.seal();
        }
        f(&mut self.doc);
        self.last_edit = Some(Instant::now());
        self.changed(window, cx);
    }

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(find) = &mut self.find {
            find.matches = self.doc.find(&find.input.read(cx).value());
            find.current = find.current.filter(|&ix| ix < find.matches.len());
        }
        self.goal_x = None;
        self.autoscroll = true;
        self.hover = None;
        window.notify_text_input_changed(&self.focus);
        self.update_completion();
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    fn moved(&mut self, offset: usize, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.doc.move_to(offset, extend);
        self.doc.seal();
        // Moving never opens the menu; it follows the caret or closes.
        if self.completion.is_some() {
            self.update_completion();
        }
        self.autoscroll = true;
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    fn horizontal(
        &mut self,
        forward: bool,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goal_x = None;
        let sel = self.doc.selection();
        let to = match (forward, extend || sel.is_empty()) {
            (true, true) => self.doc.next_boundary(self.doc.head()),
            (false, true) => self.doc.prev_boundary(self.doc.head()),
            (true, false) => sel.end,
            (false, false) => sel.start,
        };
        self.moved(to, extend, window, cx);
    }

    /// Move to `to`, a line or word or document position; vertical moves forget their x.
    fn jump(&mut self, to: usize, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.moved(to, extend, window, cx);
    }

    fn select_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.doc.select(range, false);
        self.doc.seal();
        if self.completion.is_some() {
            self.update_completion();
        }
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    /// Open the find bar, or focus it if open. A one-line selection is the first query.
    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let sel = self.doc.selection();
            let initial = &self.doc.text()[sel];
            let initial = if initial.contains('\n') { "" } else { initial }.to_owned();
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Find in note")
                    .default_value(initial)
            });
            let events = cx.subscribe_in(&input, window, |this, _, event, _, cx| match event {
                InputEvent::Change => this.search(cx),
                InputEvent::PressEnter { shift, .. } => this.step(if *shift { -1 } else { 1 }, cx),
                _ => {}
            });
            self.find = Some(Find {
                input,
                matches: Vec::new(),
                current: None,
                _events: events,
            });
            self.search(cx);
        }
        if let Some(find) = &self.find {
            find.input.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    /// Close the find bar and edit at the match it selected.
    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Match the query again, and select the first match from the selection on.
    fn search(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        find.matches = self.doc.find(&find.input.read(cx).value());
        let from = self.doc.selection().start;
        find.current = (!find.matches.is_empty()).then(|| {
            find.matches
                .iter()
                .position(|m| m.start >= from)
                .unwrap_or(0)
        });
        self.reveal(cx);
    }

    /// Select the match `delta` after the current one, wrapping round.
    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        let n = find.matches.len() as isize;
        if n == 0 {
            return;
        }
        let ix = find
            .current
            .map_or(0, |ix| (ix as isize + delta).rem_euclid(n) as usize);
        find.current = Some(ix);
        self.reveal(cx);
    }

    fn reveal(&mut self, cx: &mut Context<Self>) {
        let Some(range) = self
            .find
            .as_ref()
            .and_then(|f| f.matches.get(f.current?).cloned())
        else {
            return cx.notify();
        };
        self.doc.select(range, false);
        self.doc.seal();
        self.autoscroll = true;
        cx.notify();
    }

    fn find_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let theme = cx.theme();
        let count = match (find.current, find.matches.len()) {
            _ if find.input.read(cx).value().is_empty() => String::new(),
            (_, 0) => "No matches".into(),
            (Some(ix), n) => format!("{} of {n}", ix + 1),
            (None, n) => format!("{n} matches"),
        };
        let none = find.matches.is_empty();
        Some(
            h_flex()
                .px_2()
                .py_1()
                .gap_1()
                .border_b_1()
                .border_color(theme.border)
                // The input passes on an Escape it has no use for.
                .on_action(cx.listener(|this, _: &Escape, w, cx| this.close_find(w, cx)))
                .child(div().w(px(240.)).child(Input::new(&find.input).small()))
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(count),
                )
                .child(
                    Button::new("find-prev")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronUp)
                        .tooltip("Previous match (shift-Enter)")
                        .disabled(none)
                        .on_click(cx.listener(|this, _, _, cx| this.step(-1, cx))),
                )
                .child(
                    Button::new("find-next")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronDown)
                        .tooltip("Next match (Enter)")
                        .disabled(none)
                        .on_click(cx.listener(|this, _, _, cx| this.step(1, cx))),
                )
                .child(
                    Button::new("find-close")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip("Close (Escape)")
                        .on_click(cx.listener(|this, _, w, cx| this.close_find(w, cx))),
                )
                .into_any_element(),
        )
    }

    /// Move a viewport's height, at the kept goal x; from the first or last page, to the end.
    fn page(&mut self, down: bool, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        let head = self.doc.head();
        let end = if down { self.doc.text().len() } else { 0 };
        let to = self.caret.and_then(|caret| {
            let x = *self.goal_x.get_or_insert(caret.left());
            let h = self.scroll.bounds().size.height;
            let mid = caret.top() + caret.size.height / 2.;
            self.source_at(point(x, if down { mid + h } else { mid - h }))
        });
        let to = to.filter(|&to| to != head).unwrap_or(end);
        self.moved(to, extend, window, cx);
    }

    /// The leaf drawing the caret's byte, and the caret's index in it.
    fn caret_leaf(&self, offset: usize) -> Option<(usize, &LeafGeometry, usize)> {
        self.projection
            .leaves
            .iter()
            .enumerate()
            .find_map(|(ix, leaf)| {
                let i = leaf.to_leaf(offset)?;
                Some((ix, self.geometry.get(&leaf.key)?, i))
            })
    }

    /// Drawn leaves in document order.
    fn stops(&self) -> Vec<usize> {
        let mut stops: Vec<_> = (0..self.projection.leaves.len())
            .filter(|&ix| self.geometry.contains_key(&self.projection.leaves[ix].key))
            .collect();
        stops.sort_by_key(|&ix| self.projection.leaves[ix].source.start);
        stops
    }

    /// Move one visual line, using only the last frame's leaf geometry.
    fn vertical(&mut self, down: bool, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        let head = self.doc.head();
        let Some((leaf_ix, geo, i)) = self.caret_leaf(head).map(|(ix, g, i)| (ix, g.clone(), i))
        else {
            return self.moved(
                if down { self.doc.text().len() } else { 0 },
                extend,
                window,
                cx,
            );
        };
        let pos = geo.position_for_index(i);
        let x = *self.goal_x.get_or_insert(pos.x);
        let lh = geo.line_height();
        let y = if down {
            pos.y + lh * 1.5
        } else {
            pos.y - lh * 0.5
        };
        let bounds = geo.bounds();
        let leaf = &self.projection.leaves[leaf_ix];
        let to = if y >= bounds.top() && y < bounds.bottom() {
            leaf.to_source(geo.index_for_position(point(x, y)))
        } else {
            let stops = self.stops();
            let at = stops.iter().position(|&ix| ix == leaf_ix);
            let next = at.and_then(|at| {
                if down {
                    stops.get(at + 1)
                } else {
                    at.checked_sub(1).and_then(|p| stops.get(p))
                }
            });
            match next {
                Some(ix) => {
                    let leaf = &self.projection.leaves[*ix];
                    let geo = &self.geometry[&leaf.key];
                    let b = geo.bounds();
                    let half = geo.line_height() * 0.5;
                    let y = if down {
                        b.top() + half
                    } else {
                        b.bottom() - half
                    };
                    leaf.to_source(geo.index_for_position(point(x, y)))
                }
                None if down => self.doc.text().len(),
                None => 0,
            }
        };
        self.moved(to, extend, window, cx);
    }

    /// The source offset under a window point: the nearest leaf, then the index in it.
    fn source_at(&self, p: Point<Pixels>) -> Option<usize> {
        let distance = |b: Bounds<Pixels>| {
            let dy = f32::from((b.top() - p.y).max(p.y - b.bottom()).max(px(0.)));
            let dx = f32::from((b.left() - p.x).max(p.x - b.right()).max(px(0.)));
            dy * 1000. + dx
        };
        let (key, geo) = self
            .geometry
            .iter()
            .min_by(|a, b| distance(a.1.bounds()).total_cmp(&distance(b.1.bounds())))?;
        Some(
            self.projection
                .leaf(*key)?
                .to_source(geo.index_for_position(p)),
        )
    }

    /// The cell whose output is drawn under window point `p`.
    fn output_at(&self, p: Point<Pixels>) -> Option<usize> {
        self.projection
            .leaves
            .iter()
            .filter(|l| self.projection.outputs.contains(&l.key))
            .find(|l| {
                self.geometry
                    .get(&l.key)
                    .is_some_and(|g| g.bounds().contains(&p))
            })
            .map(|l| l.source.start)
    }

    fn decorations(&self, cx: &App) -> HashMap<u64, Vec<(Range<usize>, Hsla)>> {
        let mut out: HashMap<u64, Vec<_>> = HashMap::new();
        let sel = self.doc.selection();
        let marked = self.doc.marked();
        let theme = cx.theme();
        for leaf in &self.projection.leaves {
            let ranges = out.entry(leaf.key).or_default();
            for issue in &self.projection.issues {
                let color = if issue.error {
                    theme.danger.opacity(0.25)
                } else {
                    theme.warning.opacity(0.2)
                };
                ranges.extend(
                    leaf.leaf_ranges(&issue.range)
                        .into_iter()
                        .map(|r| (r, color)),
                );
            }
            if !sel.is_empty() {
                ranges.extend(
                    leaf.leaf_ranges(&sel)
                        .into_iter()
                        .map(|r| (r, theme.selection)),
                );
            }
            // Every match but the selected one, which the selection paints.
            if let Some(find) = &self.find {
                for (ix, m) in find.matches.iter().enumerate() {
                    if Some(ix) != find.current {
                        let color = theme.warning.opacity(0.3);
                        ranges.extend(leaf.leaf_ranges(m).into_iter().map(|r| (r, color)));
                    }
                }
            }
            if let Some(m) = &marked {
                ranges.extend(leaf.leaf_ranges(m).into_iter().map(|r| (r, theme.accent)));
            }
        }
        out.retain(|_, r| !r.is_empty());
        out
    }

    /// The checklist marker whose checkbox is drawn under window point `p`:
    /// left of the first line of a leaf that starts a checklist item's text.
    fn checkbox_at(&self, p: Point<Pixels>) -> Option<usize> {
        // The box is drawn in the item's indent, about one line height wide.
        let leaf = self.projection.leaves.iter().find_map(|leaf| {
            let geo = self.geometry.get(&leaf.key)?;
            let b = geo.bounds();
            let first_line = p.y >= b.top() && p.y < b.top() + geo.line_height();
            let in_indent = p.x < b.left() && p.x >= b.left() - geo.line_height() * 2.;
            (first_line && in_indent).then_some(leaf)
        })?;
        let text = self.doc.text();
        let at = leaf.to_source(0);
        let line = |o: usize| text[..o].rfind('\n').map_or(0, |i| i + 1);
        katib_core::parse(text)
            .items
            .into_iter()
            .find(|i| line(i.marker) == line(at) && i.marker < at)
            .map(|i| i.marker)
    }

    /// Tick or untick the checklist item at `marker`, as one undo step; the
    /// caret stays where it was, since the marker keeps its length.
    fn toggle_item(&mut self, marker: usize, window: &mut Window, cx: &mut Context<Self>) {
        let done = !self.doc.text()[marker..].starts_with("[ ]");
        let head = self.doc.head();
        self.doc.seal();
        self.edit(
            |d| {
                d.replace(Some(marker..marker + 3), if done { "[ ]" } else { "[x]" });
                d.move_to(head, false);
            },
            window,
            cx,
        );
        // The caret did not move, and may be off screen (at 0 before any click): keep the view.
        self.autoscroll = false;
        self.doc.seal();
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A click in the hover message is its button's.
        if self.over_hover(e.position) {
            return;
        }
        // Ticking a box is not editing at it: the editor keeps its focus state.
        if let Some(marker) = self.checkbox_at(e.position) {
            self.toggle_item(marker, window, cx);
            return;
        }
        if e.click_count == 1
            && !e.modifiers.shift
            && !e.modifiers.secondary(cx)
            && let Some(cell) = self.output_at(e.position)
        {
            cx.emit(EditorEvent::OutputClicked(cell));
            return;
        }
        window.focus(&self.focus, cx);
        if e.modifiers.secondary(cx)
            && let Some(offset) = self.source_at(e.position)
            && let Some(link) = katib_core::parse(self.doc.text())
                .links
                .into_iter()
                .find(|l| l.range.start <= offset && offset < l.range.end)
        {
            cx.emit(EditorEvent::OpenLink(link));
            return;
        }
        let Some(offset) = self.source_at(e.position) else {
            return;
        };
        match e.click_count {
            0 | 1 => {
                self.selecting = true;
                self.click_at = Some(offset);
                self.jump(offset, e.modifiers.shift, window, cx);
            }
            n => {
                let at = self.click_at.unwrap_or(offset);
                let range = if n == 2 {
                    self.doc.word_at(at)
                } else {
                    self.doc.line_start(at)..self.doc.line_end(at)
                };
                self.select_range(range, window, cx);
            }
        }
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.selecting
            && let Some(offset) = self.source_at(e.position)
        {
            self.moved(offset, true, window, cx);
        }
        if self.over_hover(e.position) {
            return;
        }
        let issue = self.issue_at(e.position);
        if issue.as_ref() != self.hover.as_ref().map(|(i, _)| i) {
            self.hover = issue.map(|i| (i, e.position));
            cx.notify();
        }
    }

    /// Whether window point `p` is in the hover message.
    fn over_hover(&self, p: Point<Pixels>) -> bool {
        self.hover.is_some() && self.hover_bounds.get().is_some_and(|b| b.contains(&p))
    }

    /// The q2 issue drawn under window point `p`.
    fn issue_at(&self, p: Point<Pixels>) -> Option<md::Issue> {
        let (key, geo) = self
            .geometry
            .iter()
            .find(|(_, g)| g.bounds().contains(&p))?;
        let at = self
            .projection
            .leaf(*key)?
            .to_source(geo.index_for_position(p));
        let issue = self
            .projection
            .issues
            .iter()
            .find(|i| i.range.contains(&at))?;
        Some(issue.clone())
    }

    /// Replace the text with `new`, the caret kept where it was in the text around the
    /// change, as one undo step.
    fn rewrite(&mut self, new: String, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.doc.text();
        if new == old {
            return;
        }
        let pre = old
            .bytes()
            .zip(new.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let suf = old[pre..]
            .bytes()
            .rev()
            .zip(new[pre..].bytes().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let head = match self.doc.head() {
            h if h <= pre => h,
            h if h >= old.len() - suf => new.len() - (old.len() - h),
            _ => pre,
        };
        let head = (0..=head)
            .rev()
            .find(|&h| new.is_char_boundary(h))
            .unwrap_or(0);
        self.doc.seal();
        self.edit(|d| d.replace_all(&new, head), window, cx);
        // The caret stayed: keep the view.
        self.autoscroll = false;
        self.doc.seal();
    }

    fn apply_fix(&mut self, fix: &md::Fix, window: &mut Window, cx: &mut Context<Self>) {
        let mut text = self.doc.text().to_owned();
        if text.get(fix.range.clone()).is_none() {
            return;
        }
        text.replace_range(fix.range.clone(), &fix.text);
        self.rewrite(text, window, cx);
    }

    /// Apply the fix of the q2 issue at the caret, marked or not.
    fn fix_at_caret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let head = self.doc.head();
        let fix = md::parse_qmd(self.doc.text())
            .issues
            .into_iter()
            .filter(|i| i.range.start <= head && head <= i.range.end)
            .find_map(|i| i.fix);
        if let Some(fix) = fix {
            self.apply_fix(&fix, window, cx);
        }
    }

    fn issue_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (issue, at) = self.hover.as_ref()?;
        let theme = cx.theme();
        let bounds = self.hover_bounds.clone();
        let tip = v_flex()
            .relative()
            .gap_1()
            .max_w(px(360.))
            .px_2()
            .py_1()
            .text_sm()
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .shadow_md()
            .cursor(CursorStyle::Arrow)
            .child(Label::new(issue.message.clone()))
            .when_some(issue.fix.clone(), |tip, fix| {
                tip.child(
                    Button::new("issue-fix")
                        .small()
                        .outline()
                        .label(fix.label.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_fix(&fix, window, cx);
                        })),
                )
            })
            .child(
                canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            );
        let tip = anchored().position(point(at.x, at.y + px(16.))).child(tip);
        Some(deferred(tip).with_priority(1).into_any_element())
    }
}

impl EventEmitter<EditorEvent> for LiveEditor {}

impl Focusable for LiveEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for LiveEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let started = Instant::now();
        // Unfocused, there is no caret to edit at, so no block shows its markdown.
        let head = self.focus.is_focused(window).then(|| self.doc.head());
        // Scrolling, hovering and most caret moves leave the projection as it was.
        let current = self.projected.as_ref().is_some_and(|(text, was)| {
            text == self.doc.text() && self.projection.same_raw(*was, head)
        });
        if !current {
            self.projection = reproject(
                self.doc.text(),
                head,
                self.record.as_deref(),
                &self.projection,
            );
            self.projected = Some((self.doc.text().to_owned(), head));
        }
        self.timing.project = started.elapsed();
        self.timing.started = Some(started);

        let font = cx.try_global::<NoteFont>().cloned().unwrap_or_default();
        // Heading sizes and block gaps are worked out here, before the container's size applies.
        let context = match font.size {
            Some(size) => &self.context.clone().with_body_font_size(size),
            None => &self.context,
        };
        let segments: Vec<AnyElement> = self
            .projection
            .segments
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.blocks.is_empty())
            .map(|(ix, seg)| {
                v_flex()
                    .children(seg.blocks.iter().enumerate().map(|(bix, block)| {
                        let id = ("katib-block", ((ix as u64) << 20) | bix as u64);
                        block.render_with_id(
                            id,
                            FlowPosition::at(&[block], 0, true),
                            context,
                            window,
                            cx,
                        )
                    }))
                    .into_any_element()
            })
            .collect();
        let decorations = self.decorations(cx);
        let menu = self.completion_menu(cx);
        let issue = self.issue_popover(cx);
        let find_bar = self.find_bar(cx);
        let (focus, actions) = (self.focus.clone(), self.menu_actions.clone());
        let editor = cx.entity().downgrade();
        let has_selection = !self.doc.selection().is_empty();
        let theme = cx.theme();

        v_flex()
            .size_full()
            .bg(theme.background)
            .children(find_bar)
            .child(
                div()
                    .id("katib-editor")
                    .key_context(CONTEXT)
                    .track_focus(&self.focus)
                    .cursor(CursorStyle::IBeam)
                    .flex_1()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .on_action(cx.listener(|this, _: &FixAtCaret, w, cx| this.fix_at_caret(w, cx)))
                    .on_action(cx.listener(|this, _: &FixAll, w, cx| {
                        let fixed = md::fix_all(this.doc.text());
                        this.rewrite(fixed, w, cx);
                    }))
                    .on_action(cx.listener(|this, _: &Backspace, w, cx| {
                        this.edit(Document::backspace, w, cx)
                    }))
                    .on_action(
                        cx.listener(|this, _: &Delete, w, cx| this.edit(Document::delete, w, cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &Enter, w, cx| match &this.completion {
                            Some(c) => this.accept_completion(c.selected, w, cx),
                            None => this.edit(Document::enter, w, cx),
                        }),
                    )
                    .on_action(cx.listener(|this, _: &AcceptCompletion, w, cx| {
                        match &this.completion {
                            Some(c) => this.accept_completion(c.selected, w, cx),
                            None => cx.propagate(),
                        }
                    }))
                    .on_action(cx.listener(|this, _: &Dismiss, _, cx| {
                        if this.completion.take().is_some() {
                            cx.notify();
                        } else {
                            cx.propagate();
                        }
                    }))
                    .on_action(cx.listener(|this, _: &Undo, w, cx| {
                        if this.doc.undo() {
                            this.changed(w, cx);
                        }
                    }))
                    .on_action(cx.listener(|this, _: &Redo, w, cx| {
                        if this.doc.redo() {
                            this.changed(w, cx);
                        }
                    }))
                    .on_action(
                        cx.listener(|this, _: &Left, w, cx| this.horizontal(false, false, w, cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &Right, w, cx| this.horizontal(true, false, w, cx)),
                    )
                    .on_action(cx.listener(|this, _: &SelectLeft, w, cx| {
                        this.horizontal(false, true, w, cx)
                    }))
                    .on_action(cx.listener(|this, _: &SelectRight, w, cx| {
                        this.horizontal(true, true, w, cx)
                    }))
                    .on_action(cx.listener(|this, _: &Up, w, cx| {
                        if !this.select_completion(-1, cx) {
                            this.vertical(false, false, w, cx)
                        }
                    }))
                    .on_action(cx.listener(|this, _: &Down, w, cx| {
                        if !this.select_completion(1, cx) {
                            this.vertical(true, false, w, cx)
                        }
                    }))
                    .on_action(
                        cx.listener(|this, _: &SelectUp, w, cx| this.vertical(false, true, w, cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &SelectDown, w, cx| this.vertical(true, true, w, cx)),
                    )
                    .on_action(cx.listener(|this, _: &Home, w, cx| {
                        this.jump(this.doc.line_start(this.doc.head()), false, w, cx)
                    }))
                    .on_action(cx.listener(|this, _: &End, w, cx| {
                        this.jump(this.doc.line_end(this.doc.head()), false, w, cx)
                    }))
                    .on_action(cx.listener(|this, _: &SelectHome, w, cx| {
                        this.jump(this.doc.line_start(this.doc.head()), true, w, cx)
                    }))
                    .on_action(cx.listener(|this, _: &SelectEnd, w, cx| {
                        this.jump(this.doc.line_end(this.doc.head()), true, w, cx)
                    }))
                    .on_action(cx.listener(|this, _: &WordLeft, w, cx| {
                        this.jump(this.doc.prev_word(this.doc.head()), false, w, cx)
                    }))
                    .on_action(cx.listener(|this, _: &WordRight, w, cx| {
                        this.jump(this.doc.next_word(this.doc.head()), false, w, cx)
                    }))
                    .on_action(cx.listener(|this, _: &SelectWordLeft, w, cx| {
                        this.jump(this.doc.prev_word(this.doc.head()), true, w, cx)
                    }))
                    .on_action(cx.listener(|this, _: &SelectWordRight, w, cx| {
                        this.jump(this.doc.next_word(this.doc.head()), true, w, cx)
                    }))
                    .on_action(cx.listener(|this, _: &DeleteWordBack, w, cx| {
                        this.edit(Document::delete_word_back, w, cx)
                    }))
                    .on_action(cx.listener(|this, _: &DeleteWordForward, w, cx| {
                        this.edit(Document::delete_word_forward, w, cx)
                    }))
                    .on_action(cx.listener(|this, _: &DocStart, w, cx| this.jump(0, false, w, cx)))
                    .on_action(cx.listener(|this, _: &DocEnd, w, cx| {
                        this.jump(this.doc.text().len(), false, w, cx)
                    }))
                    .on_action(
                        cx.listener(|this, _: &SelectDocStart, w, cx| this.jump(0, true, w, cx)),
                    )
                    .on_action(cx.listener(|this, _: &SelectDocEnd, w, cx| {
                        this.jump(this.doc.text().len(), true, w, cx)
                    }))
                    .on_action(cx.listener(|this, _: &OpenFind, w, cx| this.open_find(w, cx)))
                    .on_action(
                        cx.listener(|this, _: &PageUp, w, cx| this.page(false, false, w, cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &PageDown, w, cx| this.page(true, false, w, cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &SelectPageUp, w, cx| this.page(false, true, w, cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &SelectPageDown, w, cx| this.page(true, true, w, cx)),
                    )
                    .on_action(cx.listener(|this, _: &SelectAll, w, cx| {
                        this.select_range(0..this.doc.text().len(), w, cx)
                    }))
                    .on_action(cx.listener(|this, _: &Copy, _, cx| {
                        let sel = this.doc.selection();
                        if !sel.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                this.doc.text()[sel].to_owned(),
                            ));
                        }
                    }))
                    .on_action(cx.listener(|this, _: &Cut, w, cx| {
                        let sel = this.doc.selection();
                        if !sel.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                this.doc.text()[sel.clone()].to_owned(),
                            ));
                            this.doc.seal();
                            this.edit(|d| d.replace(Some(sel), ""), w, cx);
                            this.doc.seal();
                        }
                    }))
                    .on_action(cx.listener(|this, _: &Paste, w, cx| {
                        let Some(item) = cx.read_from_clipboard() else {
                            return;
                        };
                        // Files and images become attachments; the owner stores them.
                        for entry in item.entries() {
                            match entry {
                                ClipboardEntry::ExternalPaths(paths) => {
                                    cx.emit(EditorEvent::PasteFiles(paths.paths().to_vec()));
                                    return;
                                }
                                ClipboardEntry::Image(image) => {
                                    cx.emit(EditorEvent::PasteImage(
                                        image.bytes.clone(),
                                        extension(image.format),
                                    ));
                                    return;
                                }
                                ClipboardEntry::String(_) => {}
                            }
                        }
                        if let Some(text) = item.text() {
                            this.insert(&text, w, cx);
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                        let in_tip = this.over_hover(window.mouse_position());
                        if !hovered && !in_tip && this.hover.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.selecting = false),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.selecting = false),
                    )
                    .child(EditorElement {
                        editor: cx.entity(),
                        decorations,
                        child: v_flex()
                            .w_full()
                            .px_8()
                            .py_6()
                            .when_some(font.family, |d, family| d.font_family(family))
                            .when_some(font.size, |d, size| d.text_size(size))
                            .children(segments)
                            .into_any_element(),
                    })
                    .children(menu)
                    .children(issue)
                    // A right-click keeps the selection: only the left button moves the caret.
                    .context_menu(move |menu, _, cx| {
                        let menu = menu
                            .action_context(focus.clone())
                            .menu_with_disabled("Cut", Box::new(Cut), !has_selection)
                            .menu_with_disabled("Copy", Box::new(Copy), !has_selection)
                            .menu("Paste", Box::new(Paste))
                            .separator()
                            .menu("Apply q2 reformat", Box::new(FixAll));
                        let text = editor.upgrade().map(|e| e.read(cx).text().to_owned());
                        let shown: Vec<_> = actions
                            .iter()
                            .filter_map(|(label, action, when)| {
                                let disabled =
                                    when.disabled(text.as_deref().unwrap_or(""), has_selection)?;
                                Some((label.clone(), action.boxed_clone(), disabled))
                            })
                            .collect();
                        let menu = if shown.is_empty() {
                            menu
                        } else {
                            menu.separator()
                        };
                        shown
                            .into_iter()
                            .fold(menu, |menu, (label, action, disabled)| {
                                menu.menu_with_disabled(label, action, disabled)
                            })
                    }),
            )
    }
}

/// An owner's command in the right-click menu: its label, its action, and when it shows.
pub type MenuAction = (SharedString, Box<dyn Action>, MenuWhen);

/// When an owner's command shows in the right-click menu.
#[derive(Clone, Copy)]
pub enum MenuWhen {
    /// Always shown; enabled only with a selection.
    Selection,
    /// Shown, and enabled, only when this holds for the note's text.
    Text(fn(&str) -> bool),
}

impl MenuWhen {
    /// `None` to leave the command out, else whether it is disabled.
    fn disabled(self, text: &str, has_selection: bool) -> Option<bool> {
        match self {
            MenuWhen::Selection => Some(!has_selection),
            MenuWhen::Text(holds) => holds(text).then_some(false),
        }
    }
}

fn extension(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Webp => "webp",
        ImageFormat::Gif => "gif",
        ImageFormat::Svg => "svg",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Tiff => "tiff",
        ImageFormat::Ico => "ico",
        ImageFormat::Pnm => "pnm",
    }
}

/// Lays out the rendered blocks, collecting each leaf's geometry during prepaint.
/// The top of a caret at leaf byte `i`. `position_for_index` gives the line-box top,
/// but GPUI centres glyphs in the box, so half the leading sits above them.
fn caret_top(geo: &LeafGeometry, i: usize) -> Point<Pixels> {
    let at = geo.position_for_index(i);
    point(at.x, at.y + (geo.line_height() - geo.caret_height()) / 2.)
}

/// Scroll so `caret` sits at least one line inside the viewport. The new
/// offset applies from the next frame, which this requests.
fn scroll_into_view(
    scroll: &ScrollHandle,
    caret: Bounds<Pixels>,
    margin: Pixels,
    window: &mut Window,
) {
    let view = scroll.bounds();
    if view.size.height <= px(0.) {
        return;
    }
    let mut offset = scroll.offset();
    let before = offset.y;
    if caret.top() - margin < view.top() {
        offset.y += view.top() - (caret.top() - margin);
    } else if caret.bottom() + margin > view.bottom() {
        offset.y -= caret.bottom() + margin - view.bottom();
    }
    offset.y = offset.y.min(px(0.)).max(-scroll.max_offset().y);
    if offset.y != before {
        scroll.set_offset(offset);
        window.request_animation_frame();
    }
}

struct EditorElement {
    editor: Entity<LiveEditor>,
    decorations: HashMap<u64, Vec<(Range<usize>, Hsla)>>,
    child: AnyElement,
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Option<PaintQuad>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let child = self.child.request_layout(window, cx);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        (window.request_layout(style, [child], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<PaintQuad> {
        let decorations = std::mem::take(&mut self.decorations);
        let child = &mut self.child;
        let (_, geometry) = collect_leaf_geometry(decorations, || child.prepaint(window, cx));
        let caret_color = cx.theme().caret;
        self.editor.update(cx, |editor, cx| {
            editor.geometry = geometry;
            let head = editor.doc.head();
            let (_, geo, i) = editor.caret_leaf(head)?;
            let at = caret_top(geo, i);
            let caret = Bounds::new(at, size(px(2.), geo.caret_height()));
            let margin = geo.line_height();
            // The menu was placed from the last frame's caret; redraw once if it moved.
            if editor.caret.replace(caret) != Some(caret) && editor.completion.is_some() {
                cx.notify();
            }
            if std::mem::take(&mut editor.autoscroll) {
                scroll_into_view(&editor.scroll, caret, margin, window);
            }
            Some(fill(caret, caret_color))
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        caret: &mut Option<PaintQuad>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.editor.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        self.child.paint(window, cx);
        if focus.is_focused(window)
            && let Some(caret) = caret.take()
        {
            window.paint_quad(caret);
        }
        self.editor.update(cx, |editor, _| {
            if let Some(started) = editor.timing.started.take() {
                editor.timing.frame = started.elapsed();
                editor.timing.worst_frame = editor.timing.worst_frame.max(editor.timing.frame);
            }
        });
    }
}

impl EntityInputHandler for LiveEditor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.doc.range_from_utf16(&range);
        adjusted.replace(self.doc.range_to_utf16(&r));
        Some(self.doc.text()[r].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.doc.range_to_utf16(&self.doc.selection()),
            reversed: self.doc.is_reversed(),
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.doc.marked().map(|r| self.doc.range_to_utf16(&r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.unmark();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|r| self.doc.range_from_utf16(&r));
        self.edit(|d| d.replace(range, text), window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|r| self.doc.range_from_utf16(&r));
        // `selected` counts UTF-16 units within `text`; convert through a scratch document.
        let selected = selected.map(|s| Document::new(text).range_from_utf16(&s));
        self.edit(|d| d.replace_and_mark(range, text, selected), window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let r = self.doc.range_from_utf16(&range);
        let (_, geo, start) = self.caret_leaf(r.start)?;
        let a = caret_top(geo, start);
        let end = caret_top(geo, start + (r.end - r.start));
        let right = if end.y == a.y { end.x } else { a.x };
        Some(Bounds::from_corners(
            a,
            point(right, a.y + geo.caret_height()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.source_at(p).map(|o| self.doc.to_utf16(o))
    }
}

#[cfg(test)]
mod tests;
