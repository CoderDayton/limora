use crate::desktop::editor::core::{
    Rope,
    document::{ByteEdit, Journal},
    lsp::{Client, read_frame, write_frame},
    positions::*,
};
use serde_json::json;
use std::{
    io::Cursor,
    time::{Duration, Instant},
};
#[test]
fn framing_unicode_and_multiple_messages() {
    let mut bytes = vec![];
    let a = json!({"message":"你好😃"});
    write_frame(&mut bytes, &a).unwrap();
    write_frame(&mut bytes, &json!({"id":2})).unwrap();
    let mut r = Cursor::new(bytes);
    assert_eq!(read_frame(&mut r).unwrap(), Some(a));
    assert_eq!(read_frame(&mut r).unwrap(), Some(json!({"id":2})));
    assert!(read_frame(&mut r).unwrap().is_none());
}
#[test]
fn rejects_malformed_truncated_and_oversized_frames() {
    for bad in [
        b"Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}".as_slice(),
        b"Content-Length: 16777217\r\n\r\n",
        b"Content-Length: 9\r\n\r\n{}",
        b"X: 5\r\n\r\n{}",
        b"broken\r\n\r\n",
    ] {
        assert!(read_frame(&mut Cursor::new(bad)).is_err());
    }
    assert!(read_frame(&mut Cursor::new(vec![b'x'; 9000])).is_err());
}
#[test]
fn utf16_handles_astral_unicode_and_crlf() {
    let text = Rope::from("a😃中\r\nβ😃x");
    assert_eq!(byte_to_utf16(&text, 5), lsp_types::Position::new(0, 3));
    assert_eq!(
        utf16_to_scalar(&text, lsp_types::Position::new(0, 3)),
        lsp_types::Position::new(0, 2)
    );
    assert_eq!(
        utf16_to_scalar(&text, lsp_types::Position::new(0, 2)),
        lsp_types::Position::new(0, 1)
    );
    assert_eq!(
        byte_to_utf16(&text, text.len()),
        lsp_types::Position::new(1, 4)
    );
    let _ = utf16_to_scalar(&text, lsp_types::Position::new(999, 999));
}
#[test]
fn journal_replays_exact_order_and_falls_back_on_gap() {
    let before = Rope::from("a😃b");
    let mut mid = before.clone();
    mid.insert(5, "X");
    let mut after = mid.clone();
    after.remove(0..1);
    let mut journal = Journal::default();
    journal.record(
        before.clone(),
        vec![
            ByteEdit {
                start: 5,
                old_end: 5,
                new_end: 6,
                after: mid.clone(),
            },
            ByteEdit {
                start: 0,
                old_end: 1,
                new_end: 0,
                after: after.clone(),
            },
        ],
    );
    let changes = journal.changes(&before, &after);
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].range.unwrap().start.character, 3);
    assert_eq!(changes[0].text, "X");
    assert_eq!(changes[1].text, "");
    assert!(
        journal.changes(&Rope::from("unrelated"), &after)[0]
            .range
            .is_none()
    );
    journal.discard_through(&after);
    assert!(journal.changes(&before, &after)[0].range.is_none());
}
#[cfg(unix)]
#[test]
fn server_disconnect_does_not_wait_for_timeout() {
    let (client, _) = Client::spawn(
        "sh",
        &["-c".into(), "exit 0".into()],
        Duration::from_secs(5),
    )
    .unwrap();
    let start = Instant::now();
    assert!(client.request("initialize", json!({})).is_err());
    assert!(start.elapsed() < Duration::from_secs(2));
}
#[cfg(unix)]
#[test]
fn mock_lsp_initialization_diagnostics_request_timeout_and_shutdown() {
    let fixture = format!(
        "{}/src/desktop/editor/core/tests/fixtures/server.py",
        env!("CARGO_MANIFEST_DIR")
    );
    let (client, events) = Client::spawn(
        "python3",
        &["-u".into(), fixture],
        Duration::from_millis(500),
    )
    .unwrap();
    client
        .initialize("file:///tmp", serde_json::Value::Null)
        .unwrap();
    client.notify("textDocument/didOpen",json!({"textDocument":{"uri":"file:///tmp/test.rs","version":7,"languageId":"rust","text":"x"}})).unwrap();
    assert_eq!(
        client.request("echo", json!({"unicode":"😃"})).unwrap(),
        json!({"unicode":"😃"})
    );
    assert!(events.try_recv().is_ok());
    let diagnostics = client.take_diagnostics("file:///tmp/test.rs").unwrap();
    assert_eq!(diagnostics.version, Some(7));
    assert_eq!(diagnostics.diagnostics[0].message, "warning 😃");
    let start = Instant::now();
    assert!(client.request("hang", json!({})).is_err());
    assert!(start.elapsed() < Duration::from_secs(2));
    client.shutdown().unwrap();
}

#[cfg(unix)]
#[test]
fn asynchronous_requests_release_slots_on_response_and_cancellation() {
    let fixture = format!(
        "{}/src/desktop/editor/core/tests/fixtures/server.py",
        env!("CARGO_MANIFEST_DIR")
    );
    let (client, _) = Client::spawn(
        "python3",
        &["-u".into(), fixture],
        Duration::from_millis(500),
    )
    .unwrap();
    client
        .initialize("file:///tmp", serde_json::Value::Null)
        .unwrap();
    let request = client.begin_request("echo", json!({"async":true})).unwrap();
    assert_eq!(
        futures_lite::future::block_on(request.receive()).unwrap(),
        json!({"async":true})
    );
    drop(request);
    assert_eq!(client.pending_requests(), 0);
    let hung = client.begin_request("hang", json!({})).unwrap();
    assert_eq!(client.pending_requests(), 1);
    drop(hung);
    assert_eq!(client.pending_requests(), 0);
    client.shutdown().unwrap();
}
