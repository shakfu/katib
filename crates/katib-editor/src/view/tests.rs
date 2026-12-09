//! The editor in a headless window, driven by real pointer events.

use gpui_kit::base::test_support::texts;
use gpui_kit::base::text::editor_host::BlockNode;
use gpui_kit::test::TestEventExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, MouseButton, Pixels, Point, TestAppContext,
    WindowBounds, WindowOptions, point, px, size,
};

use super::LiveEditor;

/// An editor on `text` in a 600x400 window, drawn once.
fn open(cx: &mut TestAppContext, text: &str) -> (AnyWindowHandle, Entity<LiveEditor>) {
    let text = text.to_owned();
    let opened = cx.update(|cx| {
        gpui_kit::init(cx);
        super::init(cx);
        let bounds = Bounds {
            origin: Point::default(),
            size: size(px(600.), px(400.)),
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| LiveEditor::new(text, window, cx))
        })
        .expect("a test window")
    });
    cx.run_until_parked();
    opened
}

/// The text drawn in the last frame, after drawing one.
fn drawn(window: AnyWindowHandle, cx: &mut TestAppContext) -> Vec<String> {
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        texts(window).iter().map(|t| t.text().to_string()).collect()
    })
    .unwrap()
}

/// Where the leaf drawing source byte `at` is, and its line height.
fn leaf_at(
    window: AnyWindowHandle,
    editor: &Entity<LiveEditor>,
    at: usize,
    cx: &mut TestAppContext,
) -> (Bounds<Pixels>, Pixels) {
    drawn(window, cx);
    editor.read_with(cx, |e, _| {
        let leaf = e
            .projection
            .leaves
            .iter()
            .find(|l| l.source.start <= at && at < l.source.end)
            .expect("a leaf for the byte");
        let geo = &e.geometry[&leaf.key];
        (geo.bounds(), geo.line_height())
    })
}

#[gpui_kit::test]
fn ticking_a_box_keeps_the_view(cx: &mut TestAppContext) {
    let filler = "Line.\n\n".repeat(40);
    let text = format!("{filler}- [ ] task\n\n{filler}");
    let (window, editor) = open(cx, &text);
    // Scroll the task to the window's middle, far from the caret at the top.
    let (task, _) = leaf_at(window, &editor, text.find("task").unwrap(), cx);
    let offset = point(px(0.), px(200.) - task.top());
    editor.update(cx, |e, _| e.scroll.set_offset(offset));
    let (task, line) = leaf_at(window, &editor, text.find("task").unwrap(), cx);
    let scrolled = editor.read_with(cx, |e, _| e.scroll.offset());
    assert_eq!(scrolled, offset);
    // The box is drawn in the item's indent, left of its text.
    let checkbox = point(task.left() - line * 0.75, task.top() + line / 2.);
    cx.update_window(window, |_, window, cx| {
        window.pointer_down(checkbox, MouseButton::Left, cx);
        window.pointer_up(checkbox, MouseButton::Left, cx);
    })
    .unwrap();
    drawn(window, cx);
    editor.read_with(cx, |e, _| {
        assert!(e.text().contains("- [x] task"));
        assert_eq!(e.head(), 0);
        assert_eq!(e.scroll.offset(), scrolled);
    });
}

#[gpui_kit::test]
fn hovering_a_mark_shows_q2s_message(cx: &mut TestAppContext) {
    let text = "Fine.\n\nA **bold\n";
    let (window, editor) = open(cx, text);
    let (marked, line) = leaf_at(window, &editor, text.find("bold").unwrap(), cx);
    let message = "q2 cannot read this block: Unclosed Strong Star Emphasis (Q-2-13)";
    let over = point(marked.left() + px(4.), marked.top() + line / 2.);
    cx.update_window(window, |_, window, cx| window.pointer_move(over, None, cx))
        .unwrap();
    let texts = drawn(window, cx);
    let state = editor.read_with(cx, |e, _| {
        format!("{:?} {:?} {:?}", e.hover, e.projection.issues, marked)
    });
    assert!(texts.iter().any(|t| t == message), "{texts:?} {state}");
    // The unmarked paragraph shows nothing.
    let (fine, line) = leaf_at(window, &editor, 0, cx);
    let away = point(fine.left() + px(4.), fine.top() + line / 2.);
    cx.update_window(window, |_, window, cx| window.pointer_move(away, None, cx))
        .unwrap();
    assert!(!drawn(window, cx).iter().any(|t| t == message));
}

#[gpui_kit::test]
fn a_click_shows_the_blocks_markdown(cx: &mut TestAppContext) {
    let text = "# Title\n\nA **bold** word.\n";
    let (window, editor) = open(cx, text);
    assert!(drawn(window, cx).iter().any(|t| t == "A bold word."));
    let (para, line) = leaf_at(window, &editor, text.find("bold").unwrap(), cx);
    let at = point(para.left() + px(2.), para.top() + line / 2.);
    cx.update_window(window, |_, window, cx| {
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    let texts = drawn(window, cx);
    assert!(texts.iter().any(|t| t == "A **bold** word."), "{texts:?}");
    // The heading, off the caret, stays formatted.
    assert!(texts.iter().any(|t| t == "Title"), "{texts:?}");
}

#[gpui_kit::test]
fn callouts_draw_as_titled_boxes(cx: &mut TestAppContext) {
    let text = "::: {.callout-note}\nPlain.\n:::\n\n::: {.callout-tip}\n## Own title\n\nBody.\n:::\n\n::: {.aside}\nQuoted.\n:::\n";
    let (window, editor) = open(cx, text);
    let texts = drawn(window, cx);
    for shown in ["Note", "Plain.", "Own title", "Body.", "Quoted."] {
        assert!(texts.iter().any(|t| t == shown), "{shown:?} in {texts:?}");
    }
    // The heading replaces the type's name; a div of another class has none.
    assert!(
        !texts.iter().any(|t| t == "Tip" || t == "Aside"),
        "{texts:?}"
    );
    let names = editor.read_with(cx, |e, _| {
        e.projection
            .segments
            .iter()
            .flat_map(|s| &s.blocks)
            .filter_map(|b| match b {
                BlockNode::Surface { name, .. } => Some(name.to_string()),
                BlockNode::Blockquote { .. } => Some("quote".into()),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(names, ["callout-note", "callout-tip-titled", "quote"]);
    // The heading draws in a title box, as a paragraph, not as a heading.
    let title = editor.read_with(cx, |e, _| {
        e.projection
            .segments
            .iter()
            .flat_map(|s| &s.blocks)
            .find_map(|b| match b {
                BlockNode::Surface { name, children, .. } if name == "callout-tip-titled" => {
                    match &children[0] {
                        BlockNode::Surface { name, children, .. } => Some((
                            name.to_string(),
                            matches!(children[..], [BlockNode::Paragraph(_)]),
                        )),
                        _ => None,
                    }
                }
                _ => None,
            })
    });
    assert_eq!(title, Some(("callout-tip-title".into(), true)));
}

#[gpui_kit::test]
fn q2_spans_draw_their_text_and_map_to_it(cx: &mut TestAppContext) {
    let text = "Some [under]{.underline} and [marked]{.mark} text, see @fig-a.\n";
    let (window, editor) = open(cx, text);
    let texts = drawn(window, cx);
    assert!(
        texts
            .iter()
            .any(|t| t == "Some under and marked text, see @fig-a."),
        "{texts:?}"
    );
    let leaf = editor.read_with(cx, |e, _| e.projection.leaves[0].clone());
    assert_eq!(leaf.to_source(5), text.find("under]").unwrap());
    assert_eq!(leaf.to_source(15), text.find("marked]").unwrap());
}
