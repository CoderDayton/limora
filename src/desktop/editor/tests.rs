use super::element::RowLayout;
use super::{
    CodeEditor, EditorOptions,
    core::{buffer::Selection, search::SearchOptions},
};
use gpui::{
    EntityInputHandler, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext,
    point, px,
};
use std::time::Duration;

#[gpui::test]
fn native_typing_grapheme_delete_and_undo(cx: &mut TestAppContext) {
    let (editor, cx) = cx.add_window_view(|w, cx| CodeEditor::new(EditorOptions::default(), w, cx));
    cx.update(|w, cx| editor.update(cx, |e, cx| e.focus(w, cx)));
    cx.refresh().unwrap();
    cx.simulate_input("a👩‍💻");
    cx.simulate_keystrokes("backspace");
    cx.update(|_, cx| assert_eq!(editor.read(cx).text().to_string(), "a"));
    cx.simulate_keystrokes("ctrl-z");
    cx.update(|_, cx| assert_eq!(editor.read(cx).text().to_string(), "a👩‍💻"));
}
#[gpui::test]
fn completion_keyboard_inserts_and_undoes_atomically(cx: &mut TestAppContext) {
    let (editor, cx) = cx.add_window_view(|w, cx| {
        CodeEditor::new(
            EditorOptions {
                source: "pri".into(),
                ..Default::default()
            },
            w,
            cx,
        )
    });
    cx.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.set_selections(vec![Selection::caret(3)], w, cx).unwrap();
            e.focus(w, cx);
            e.present_completions(
                0,
                vec![lsp_types::CompletionItem {
                    label: "print".into(),
                    insert_text: Some("print!()".into()),
                    ..Default::default()
                }],
                cx,
            );
        })
    });
    cx.refresh().unwrap();
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| assert_eq!(editor.read(cx).text().to_string(), "print!()"));
    cx.simulate_keystrokes("ctrl-z");
    cx.update(|_, cx| assert_eq!(editor.read(cx).text().to_string(), "pri"));
}
#[gpui::test]
fn viewport_is_bounded_for_large_documents(cx: &mut TestAppContext) {
    let (editor, cx) = cx.add_window_view(|w, cx| {
        CodeEditor::new(
            EditorOptions {
                source: "let answer=42;\n".repeat(100_000),
                ..Default::default()
            },
            w,
            cx,
        )
    });
    cx.refresh().unwrap();
    cx.update(|_, cx| {
        let stats = editor.read(cx).render_stats();
        assert!(stats.visible_rows > 0 && stats.visible_rows < 200);
        assert!(stats.shape_cache_entries < 200);
    });
}
#[gpui::test]
fn ime_composition_uses_utf16_and_one_undo(cx: &mut TestAppContext) {
    let (editor, cx) = cx.add_window_view(|w, cx| {
        CodeEditor::new(
            EditorOptions {
                source: "A😃Z".into(),
                ..Default::default()
            },
            w,
            cx,
        )
    });
    cx.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.replace_and_mark_text_in_range(Some(1..3), "é🙂", Some(1..3), w, cx);
            assert_eq!(e.text().to_string(), "Aé🙂Z");
            assert_eq!(e.selected_text_range(false, w, cx).unwrap().range, 2..4);
            e.replace_and_mark_text_in_range(None, "漢", Some(1..1), w, cx);
            e.unmark_text(w, cx);
            e.focus(w, cx);
            assert_eq!(e.text().to_string(), "A漢Z");
        })
    });
    cx.refresh().unwrap();
    cx.simulate_keystrokes("ctrl-z");
    cx.update(|_, cx| assert_eq!(editor.read(cx).text().to_string(), "A😃Z"));
}
#[gpui::test]
fn diagnostics_clear_after_edits_and_readonly_blocks_input(cx: &mut TestAppContext) {
    let (editor, cx) = cx.add_window_view(|w, cx| {
        CodeEditor::new(
            EditorOptions {
                source: "x".into(),
                ..Default::default()
            },
            w,
            cx,
        )
    });
    cx.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.set_diagnostics(
                vec![lsp_types::Diagnostic {
                    range: lsp_types::Range::new(
                        lsp_types::Position::new(0, 0),
                        lsp_types::Position::new(0, 1),
                    ),
                    severity: Some(lsp_types::DiagnosticSeverity::ERROR),
                    message: "test error".into(),
                    ..Default::default()
                }],
                cx,
            );
            assert_eq!(e.diagnostics().len(), 1);
            e.insert("a", w, cx).unwrap();
            assert!(e.diagnostics().is_empty());
            e.set_read_only(true, cx);
            e.replace_text_in_range(None, "BAD", w, cx);
            assert_eq!(e.text().to_string(), "ax");
        })
    });
    cx.refresh().unwrap();
}
#[gpui::test]
fn native_multicaret_edit_and_overlapping_lsp_rejection(cx: &mut TestAppContext) {
    let (editor, cx) = cx.add_window_view(|w, cx| {
        CodeEditor::new(
            EditorOptions {
                source: "one two".into(),
                ..Default::default()
            },
            w,
            cx,
        )
    });
    cx.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.set_selections(vec![Selection::caret(3), Selection::caret(7)], w, cx)
                .unwrap();
            e.insert("!", w, cx).unwrap();
            assert_eq!(e.text().to_string(), "one! two!");
            let edit = |a, b| lsp_types::TextEdit {
                range: lsp_types::Range::new(
                    lsp_types::Position::new(0, a),
                    lsp_types::Position::new(0, b),
                ),
                new_text: "BAD".into(),
            };
            assert!(
                e.apply_lsp_edits(vec![edit(0, 3), edit(2, 4)], w, cx)
                    .is_err()
            );
            assert_eq!(e.text().to_string(), "one! two!");
        })
    });
}

fn editor_with<'a>(
    source: &str,
    carets: &[usize],
    cx: &'a mut TestAppContext,
) -> (gpui::Entity<CodeEditor>, &'a mut gpui::VisualTestContext) {
    let source = source.to_owned();
    let (editor, cx) = cx.add_window_view(move |w, cx| {
        CodeEditor::new(
            EditorOptions {
                source,
                ..Default::default()
            },
            w,
            cx,
        )
    });
    let carets: Vec<Selection> = carets.iter().map(|&at| Selection::caret(at)).collect();
    cx.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.set_selections(carets, w, cx).unwrap();
            e.focus(w, cx);
        })
    });
    cx.refresh().unwrap();
    (editor, cx)
}

fn heads(editor: &gpui::Entity<CodeEditor>, cx: &mut gpui::VisualTestContext) -> Vec<usize> {
    cx.update(|_, cx| {
        editor
            .read(cx)
            .selections()
            .iter()
            .map(|s| s.head)
            .collect()
    })
}

#[gpui::test]
fn every_caret_moves_down_and_up(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with("ab\ncd\nef\ngh", &[1, 4], cx);
    cx.simulate_keystrokes("down");
    assert_eq!(heads(&editor, cx), vec![4, 7]);
    // Up from the first line goes to the document's start.
    cx.simulate_keystrokes("up up");
    assert_eq!(heads(&editor, cx), vec![0, 1]);
}

#[gpui::test]
fn words_home_and_end(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with("    let value = 1;", &[17], cx);
    cx.simulate_keystrokes("ctrl-left");
    assert_eq!(heads(&editor, cx), vec![16]);
    cx.simulate_keystrokes("home");
    assert_eq!(heads(&editor, cx), vec![4]);
    cx.simulate_keystrokes("home");
    assert_eq!(heads(&editor, cx), vec![0]);
    cx.simulate_keystrokes("end ctrl-backspace");
    cx.update(|_, cx| assert_eq!(editor.read(cx).text().to_string(), "    let value = 1"));
}

#[gpui::test]
fn copy_and_cut_take_the_line_without_a_selection(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with("one\ntwo\nthree", &[5], cx);
    cx.simulate_keystrokes("ctrl-x");
    cx.update(|_, cx| {
        assert_eq!(editor.read(cx).text().to_string(), "one\nthree");
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("two\n"));
    });
}

#[gpui::test]
fn find_moves_through_matches_and_replaces(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with("let a = foo; foo(); Foo", &[0], cx);
    cx.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.set_search("foo", SearchOptions::default(), w, cx)
                .unwrap();
            // Case is ignored by default.
            assert_eq!(e.match_status(), (Some(1), 3));
            e.find_next(true, w, cx);
            assert_eq!(e.match_status(), (Some(2), 3));
            e.find_next(false, w, cx);
            e.find_next(false, w, cx);
            assert_eq!(e.match_status(), (Some(3), 3));
            // set_search selects from the caret, which is on match 3 here.
            e.set_selections(vec![Selection::caret(0)], w, cx).unwrap();
            e.set_search("foo", SearchOptions::default(), w, cx)
                .unwrap();
            e.replace_next("bar", w, cx);
            assert!(e.text().to_string().starts_with("let a = bar;"));
            // The rest go in one step, undone together.
            assert_eq!(e.replace_all("x", w, cx), 2);
            assert_eq!(e.text().to_string(), "let a = bar; x(); x");
            assert_eq!(e.match_status().1, 0);
        })
    });
    cx.simulate_keystrokes("ctrl-z");
    cx.update(|_, cx| {
        assert_eq!(
            editor.read(cx).text().to_string(),
            "let a = bar; foo(); Foo"
        )
    });
}

#[gpui::test]
fn regex_replace_fills_in_groups_and_bad_patterns_clear(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with("x=1 y=2", &[0], cx);
    cx.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let regex = SearchOptions {
                regex: true,
                ..Default::default()
            };
            e.set_search(r"(\w)=(\d)", regex, w, cx).unwrap();
            assert_eq!(e.replace_all("$2=$1", w, cx), 2);
            assert_eq!(e.text().to_string(), "1=x 2=y");
            assert!(e.set_search("(", regex, w, cx).is_err());
            assert_eq!(e.match_status().1, 0);
        })
    });
}

#[gpui::test]
fn every_match_gets_a_caret(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with("a.x a.x a.x", &[0], cx);
    cx.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.set_search("a.", SearchOptions::default(), w, cx).unwrap();
            e.select_all_matches(w, cx);
        })
    });
    cx.simulate_input("b.");
    cx.update(|_, cx| assert_eq!(editor.read(cx).text().to_string(), "b.x b.x b.x"));
}
#[gpui::test]
fn long_lines_wrap_and_down_moves_within_them(cx: &mut TestAppContext) {
    let line = "word ".repeat(400);
    let (editor, cx) = cx.add_window_view(|w, cx| {
        CodeEditor::new(
            EditorOptions {
                source: format!("{line}\nnext\n"),
                word_wrap: true,
                ..Default::default()
            },
            w,
            cx,
        )
    });
    cx.update(|w, cx| editor.update(cx, |e, cx| e.focus(w, cx)));
    cx.refresh().unwrap();
    let rows = editor.read_with(cx, |e, _| e.wrap.as_ref().map(|w| w.total()));
    assert!(
        rows.is_some_and(|rows| rows > 4),
        "the long line wraps: {rows:?}"
    );
    cx.simulate_keystrokes("down");
    let head = heads(&editor, cx)[0];
    assert!(
        head > 0 && head < line.len(),
        "down stays in the wrapped line: {head}"
    );
    cx.update(|_, cx| editor.update(cx, |e, cx| e.set_word_wrap(false, cx)));
    cx.refresh().unwrap();
    assert!(editor.read_with(cx, |e, _| e.wrap.is_none()));
}
fn glyph_point(
    editor: &gpui::Entity<CodeEditor>,
    cx: &mut VisualTestContext,
    row: usize,
    x: impl Fn(&RowLayout) -> Pixels,
) -> Point<Pixels> {
    editor.read_with(cx, |e, _| {
        let layout = e.rows.iter().find(|r| r.row == row).unwrap();
        layout.origin + point(x(layout), px(e.options.line_height / 2.))
    })
}

fn glyph(index: usize) -> impl Fn(&RowLayout) -> Pixels {
    move |layout| layout.line.x_for_index(index) + px(1.)
}

fn past_hover_delay(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
}

fn move_to(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::default());
}

fn right_click(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
}

fn warning(line: u32, start: u32, end: u32, message: &str) -> lsp_types::Diagnostic {
    lsp_types::Diagnostic {
        range: lsp_types::Range::new(
            lsp_types::Position::new(line, start),
            lsp_types::Position::new(line, end),
        ),
        severity: Some(lsp_types::DiagnosticSeverity::WARNING),
        message: message.into(),
        ..Default::default()
    }
}

#[gpui::test]
fn only_characters_under_the_pointer_are_hover_targets(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with("let value = 1;   \n\n    next", &[0], cx);
    let target = |cx: &mut VisualTestContext, row, x: &dyn Fn(&RowLayout) -> Pixels| {
        let at = glyph_point(&editor, cx, row, x);
        editor.read_with(cx, |e, _| e.hover_target(at))
    };
    assert_eq!(target(cx, 0, &glyph(5)), Some(4..9));
    assert_eq!(target(cx, 0, &glyph(10)), Some(10..11));
    assert_eq!(target(cx, 0, &glyph(15)), None);
    assert_eq!(target(cx, 0, &|l| l.line.width + px(40.)), None);
    assert_eq!(target(cx, 1, &glyph(0)), None);
    assert_eq!(target(cx, 2, &glyph(1)), None);
    assert_eq!(target(cx, 2, &glyph(5)), Some(23..27));
}

#[gpui::test]
fn a_hover_stays_while_the_pointer_crosses_to_it(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with("bad\ngood", &[0], cx);
    cx.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let found = vec![warning(0, 0, 3, "first"), warning(1, 0, 4, "second")];
            e.set_diagnostics(found, cx);
        })
    });
    cx.refresh().unwrap();
    let shown = |cx: &mut VisualTestContext| {
        editor.read_with(cx, |e, _| e.hover.shown.as_ref().map(|s| s.range.clone()))
    };
    let first = glyph_point(&editor, cx, 0, glyph(1));
    let second = glyph_point(&editor, cx, 1, glyph(1));
    move_to(cx, first);
    assert_eq!(shown(cx), None, "nothing shows before the delay");
    past_hover_delay(cx);
    assert_eq!(shown(cx), Some(0..3));
    move_to(cx, second);
    cx.update(|_, cx| editor.update(cx, |e, cx| e.popup_hover(true, cx)));
    past_hover_delay(cx);
    assert_eq!(shown(cx), Some(0..3), "the card under the pointer stays");
    cx.update(|_, cx| editor.update(cx, |e, cx| e.popup_hover(false, cx)));
    past_hover_delay(cx);
    assert_eq!(shown(cx), None, "leaving the card closes it");
    move_to(cx, second);
    past_hover_delay(cx);
    assert_eq!(shown(cx), Some(4..8));
}

#[gpui::test]
fn hover_can_be_turned_off(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with("bad", &[0], cx);
    cx.update(|_, cx| {
        editor.update(cx, |e, cx| {
            e.set_diagnostics(vec![warning(0, 0, 3, "first")], cx);
            let assist = super::Assist {
                hover: false,
                ..Default::default()
            };
            e.set_assist(assist, cx);
        })
    });
    cx.refresh().unwrap();
    let at = glyph_point(&editor, cx, 0, glyph(1));
    move_to(cx, at);
    past_hover_delay(cx);
    assert!(editor.read_with(cx, |e, _| e.hover.shown.is_none()));
}

#[gpui::test]
fn right_click_opens_the_menu_and_keeps_a_selection_under_it(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with("alpha beta", &[0], cx);
    cx.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let words = Selection { anchor: 0, head: 5 };
            e.set_selections(vec![words], w, cx).unwrap();
        })
    });
    cx.refresh().unwrap();
    let inside = glyph_point(&editor, cx, 0, glyph(2));
    right_click(cx, inside);
    editor.read_with(cx, |e, _| {
        assert!(e.context_menu.is_some());
        assert_eq!(e.selections()[0].range(), 0..5);
    });
    cx.simulate_keystrokes("escape");
    assert!(editor.read_with(cx, |e, _| e.context_menu.is_none()));
    let outside = glyph_point(&editor, cx, 0, |l| l.line.x_for_index(8));
    right_click(cx, outside);
    assert_eq!(heads(&editor, cx), vec![8]);
}

#[gpui::test]
fn brackets_pair_while_typing(cx: &mut TestAppContext) {
    let (editor, cx) = cx.add_window_view(|w, cx| CodeEditor::new(EditorOptions::default(), w, cx));
    let text = |cx: &mut gpui::VisualTestContext| editor.read_with(cx, |e, _| e.text().to_string());
    cx.update(|w, cx| editor.update(cx, |e, cx| e.focus(w, cx)));
    cx.refresh().unwrap();
    cx.simulate_input("f(x");
    assert_eq!(text(cx), "f(x)");
    // The closer types over the one already there.
    cx.simulate_input(") {");
    assert_eq!(text(cx), "f(x) {}");
    cx.simulate_keystrokes("enter");
    assert_eq!(text(cx), "f(x) {\n    \n}");
    cx.simulate_input("[");
    cx.simulate_keystrokes("backspace");
    assert_eq!(text(cx), "f(x) {\n    \n}");
    // Each step undoes on its own: the backspace, the pair, then the Enter.
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(text(cx), "f(x) {\n    []\n}");
    cx.simulate_keystrokes("ctrl-z ctrl-z");
    assert_eq!(text(cx), "f(x) {}");
}
