use crate::desktop::editor::core::{
    LineType,
    annotations::Diagnostics,
    buffer::{Buffer, HistoryLimits, Selection},
    display::DisplayLine,
};
#[test]
fn atomic_edits_and_undo_restore_document_and_selection() {
    let mut b = Buffer::new("A😃B\nsecond");
    b.set_selections(vec![Selection::caret(1), Selection::caret(6)])
        .unwrap();
    b.insert("!").unwrap();
    assert_eq!(b.text().to_string(), "A!😃B!\nsecond");
    assert_eq!(b.selections()[0].head, 2);
    assert_eq!(b.selections()[1].head, 8);
    let revision = b.revision();
    b.undo().unwrap();
    assert_eq!(b.text().to_string(), "A😃B\nsecond");
    assert!(b.revision() > revision);
    b.redo().unwrap();
    assert_eq!(b.text().to_string(), "A!😃B!\nsecond");
    let before = b.text().to_string();
    assert!(
        b.apply(vec![(0..2, "x".into()), (1..3, "y".into())])
            .is_err()
    );
    assert_eq!(b.text().to_string(), before);
    assert!(b.apply(vec![(3..4, "x".into())]).is_err());
    assert_eq!(b.text().to_string(), before);
}
#[test]
fn grapheme_cursor_handles_combining_emoji_and_rope_chunk_boundaries() {
    let text = format!("{}e\u{301}👩‍💻\r\nZ", "a".repeat(4095));
    let b = Buffer::new(&text);
    let start = 4095;
    let a = b.next_grapheme(start);
    assert_eq!(&text[start..a], "e\u{301}");
    let end = b.next_grapheme(a);
    assert_eq!(&text[a..end], "👩‍💻");
    assert_eq!(b.previous_grapheme(end), a);
    let newline = b.next_grapheme(end);
    assert_eq!(&text[end..newline], "\r\n");
    assert_eq!(b.previous_grapheme(newline), end);
}
#[test]
fn composition_is_one_undo_transaction_and_new_edit_clears_redo() {
    let mut b = Buffer::new("");
    b.begin_composition();
    b.insert("n").unwrap();
    b.set_selections(vec![Selection { anchor: 0, head: 1 }])
        .unwrap();
    b.insert("你").unwrap();
    b.commit_composition();
    assert_eq!(b.text().to_string(), "你");
    b.undo().unwrap();
    assert_eq!(b.text().to_string(), "");
    b.redo().unwrap();
    assert_eq!(b.text().to_string(), "你");
    b.undo().unwrap();
    b.insert("X").unwrap();
    assert!(b.redo().is_none());
}
#[test]
fn tab_display_roundtrips_boundaries() {
    let line = DisplayLine::new("a\t😃\tx", 4);
    for i in [0, 1, 2, 6, 7, 8] {
        assert_eq!(line.to_source(line.to_display(i)), i);
    }
    assert_eq!(line.text, "a   😃  x");
}
#[test]
fn diagnostic_interval_index_matches_linear_oracle() {
    let text = crate::desktop::editor::core::Rope::from("x".repeat(1000));
    let items = (0..100)
        .map(|i| lsp_types::Diagnostic {
            range: lsp_types::Range::new(
                lsp_types::Position::new(0, i * 7),
                lsp_types::Position::new(0, i * 7 + 23),
            ),
            message: i.to_string(),
            ..Default::default()
        })
        .collect();
    let index = Diagnostics::new(&text, items);
    for start in (0..900).step_by(3) {
        let mut got = index
            .query(start..start + 11)
            .into_iter()
            .map(|d| d.message.parse::<usize>().unwrap())
            .collect::<Vec<_>>();
        got.sort_unstable();
        let expected = (0..100)
            .filter(|i| i * 7 < start + 11 && i * 7 + 23 > start)
            .collect::<Vec<_>>();
        assert_eq!(got, expected);
    }
}
#[test]
fn history_budget_and_line_metric() {
    let mut b = Buffer::new("\n");
    b.history_limits(HistoryLimits {
        transactions: 2,
        edited_bytes: 100,
    });
    for _ in 0..4 {
        b.insert("x").unwrap();
    }
    assert_eq!(b.text().len_lines(LineType::LF), 2);
    assert!(b.undo().is_some());
    assert!(b.undo().is_some());
    assert!(b.undo().is_none());
}

#[test]
fn multicaret_prefix_mapping_and_empty_edits_preserve_invariants() {
    let source = "abcdef".repeat(1024);
    let mut b = Buffer::new(&source);
    let selections = (0..1024)
        .map(|i| Selection::caret(i * 6 + 3))
        .collect::<Vec<_>>();
    b.set_selections(selections).unwrap();
    b.insert("X").unwrap();
    assert_eq!(b.text().to_string(), "abcXdef".repeat(1024));
    for (i, s) in b.selections().iter().enumerate() {
        assert_eq!(s.head, i * 7 + 4);
    }
    let revision = b.revision();
    b.apply(vec![]).unwrap();
    b.apply(vec![(0..0, String::new())]).unwrap();
    assert_eq!(revision, b.revision());
}
