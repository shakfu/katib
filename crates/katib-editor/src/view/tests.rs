//! The editor in a headless window, driven by real pointer events.

use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestEventExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, MouseButton, Pixels, Point, TestAppContext,
    WindowBounds, WindowOptions, point, px, size,
};

use super::LiveEditor;
use katib_core::md;

/// An editor on `text` in a 600x400 window, drawn once.
fn open(cx: &mut TestAppContext, text: &str) -> (AnyWindowHandle, Entity<LiveEditor>) {
    let text = text.to_owned();
    let opening = cx.update(|cx| {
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
    });
    let opened = cx
        .foreground_executor()
        .block_test(opening)
        .expect("a test window");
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
#[gpui_kit::test]
fn a_marks_fix_applies_from_its_message(cx: &mut TestAppContext) {
    let text = "Fine.\n\nTitle\n=====\n\nEnd.\n";
    let (window, editor) = open(cx, text);
    let (marked, line) = leaf_at(window, &editor, text.find("Title").unwrap(), cx);
    let over = point(marked.left() + px(4.), marked.top() + line / 2.);
    cx.update_window(window, |_, window, cx| window.pointer_move(over, None, cx))
        .unwrap();
    drawn(window, cx);
    let label = editor.read_with(cx, |e, _| {
        e.hover
            .as_ref()
            .and_then(|(i, _)| i.fix.as_ref())
            .map(|f| f.label.clone())
    });
    assert_eq!(label.as_deref(), Some("Write as a # heading"));
    // The pointer moves into the message, which stays, and clicks its button.
    let tip = editor
        .read_with(cx, |e, _| e.hover_bounds.get())
        .expect("the message's bounds");
    let button = point(tip.left() + px(16.), tip.bottom() - px(12.));
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(button, None, cx)
    })
    .unwrap();
    drawn(window, cx);
    assert!(editor.read_with(cx, |e, _| e.hover.is_some()));
    cx.update_window(window, |_, window, cx| {
        window.pointer_down(button, MouseButton::Left, cx);
        window.pointer_up(button, MouseButton::Left, cx);
    })
    .unwrap();
    drawn(window, cx);
    editor.read_with(cx, |e, _| {
        assert_eq!(e.text(), "Fine.\n\n# Title\n\nEnd.\n");
        assert_eq!(e.head(), 0);
        assert!(e.hover.is_none() && e.issues.is_empty());
    });
}

#[gpui_kit::test]
fn fixes_apply_at_the_caret_and_to_the_whole_note(cx: &mut TestAppContext) {
    let text = "See [a][r].\n\n[r]: https://r.org\n\nTitle\n---\n";
    let (window, editor) = open(cx, text);
    // The caret's block shows no marks, but its fix applies.
    let at = text.find("[a]").unwrap() + 1;
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |e, cx| {
            window.focus(&e.focus, cx);
            e.doc.move_to(at, false);
        })
    })
    .unwrap();
    cx.simulate_keystrokes(window, "cmd-.");
    let fixed = "See [a](https://r.org).\n\n[r]: https://r.org\n\nTitle\n---\n";
    assert_eq!(editor.read_with(cx, |e, _| e.text().to_owned()), fixed);
    assert_eq!(editor.read_with(cx, |e, _| e.head()), at);
    cx.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(super::FixAll), cx)
    })
    .unwrap();
    assert_eq!(
        editor.read_with(cx, |e, _| e.text().to_owned()),
        "See [a](https://r.org).\n\n## Title\n"
    );
    // One undo step.
    cx.simulate_keystrokes(window, "cmd-z");
    assert_eq!(editor.read_with(cx, |e, _| e.text().to_owned()), fixed);
}

#[gpui_kit::test]
fn hovering_a_q2_mark_shows_its_message(cx: &mut TestAppContext) {
    // The mark starts its line, where the pointer goes.
    let text = "Fine.\n\n**bold\n";
    let (window, editor) = open(cx, text);
    let at = text.find("**").unwrap();
    let message = "Unclosed Strong Star Emphasis (Q-2-13)";
    let issue = md::Issue {
        range: at..at + 2,
        error: true,
        message: message.into(),
        fix: None,
    };
    editor.update(cx, |e, cx| e.set_q2_issues(text.into(), vec![issue], cx));
    let (marked, line) = leaf_at(window, &editor, text.find("bold").unwrap(), cx);
    let over = point(marked.left() + px(4.), marked.top() + line / 2.);
    cx.update_window(window, |_, window, cx| window.pointer_move(over, None, cx))
        .unwrap();
    let texts = drawn(window, cx);
    let state = editor.read_with(cx, |e, _| format!("{:?} {:?}", e.hover, e.issues));
    assert!(texts.iter().any(|t| t == message), "{texts:?} {state}");
    // The unmarked paragraph shows nothing.
    let (fine, line) = leaf_at(window, &editor, 0, cx);
    let away = point(fine.left() + px(4.), fine.top() + line / 2.);
    cx.update_window(window, |_, window, cx| window.pointer_move(away, None, cx))
        .unwrap();
    assert!(!drawn(window, cx).iter().any(|t| t == message));
}

#[gpui_kit::test]
fn q2_marks_move_with_edits_until_q2_reports_again(cx: &mut TestAppContext) {
    let text = "A **bold\n\nEnd.\n";
    let (window, editor) = open(cx, text);
    let at = text.find("**").unwrap();
    let issue = md::Issue {
        range: at..at + 2,
        error: true,
        message: "m".into(),
        fix: None,
    };
    editor.update(cx, |e, cx| e.set_q2_issues(text.into(), vec![issue], cx));
    drawn(window, cx);
    let marked = |cx: &mut TestAppContext| {
        editor.read_with(cx, |e, _| {
            e.issues
                .iter()
                .map(|i| e.text()[i.range.clone()].to_owned())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(marked(cx), ["**"]);
    // Typing at the end, away from the mark: the mark stays on the same bytes.
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |e, cx| {
            window.focus(&e.focus, cx);
            e.doc.move_to(e.text().len(), false);
        })
    })
    .unwrap();
    cx.simulate_input(window, "More.");
    drawn(window, cx);
    assert_eq!(marked(cx), ["**"]);
    // Typing inside it: gone until q2 reports again.
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |e, _| e.doc.move_to(at + 1, false));
        window.refresh();
    })
    .unwrap();
    cx.simulate_input(window, "x");
    // The caret's segment shows no marks; leave it to see the rest.
    cx.update_window(window, |_, window, cx| window.blur(cx))
        .unwrap();
    drawn(window, cx);
    assert!(marked(cx).is_empty());
}
