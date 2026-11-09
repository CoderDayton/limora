use crate::desktop::editor::core::{
    Rope,
    syntax::{Limits, Run, SyntaxCache, SyntaxService, Token, languages},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
#[test]
fn broad_grammar_pack_and_real_rust_tokens() {
    assert!(languages().len() > 100);
    let text = Rope::from("fn main() { let x = \"hello\"; // hi\n}\n");
    let mut cache = SyntaxCache::new("rust", Limits::default());
    let lines = cache.render(&text, 0..2, || false).unwrap();
    assert!(lines[0].1.iter().any(|r| r.token == Token::String));
    assert!(lines[0].1.iter().any(|r| r.token == Token::Comment));
    let parsed = cache.stats().parsed_lines;
    cache.render(&text, 0..2, || false).unwrap();
    assert_eq!(cache.stats().parsed_lines, parsed);
    assert_eq!(cache.stats().cache_hits, 2);
}
#[test]
fn multiline_incremental_matches_fresh_parse_with_line_insertion() {
    let mut cache = SyntaxCache::new("rust", Limits::default());
    let before = Rope::from("fn f() {\nlet x=1;\nlet y=2;\n}\n");
    cache.render(&before, 0..5, || false).unwrap();
    for source in [
        "fn f() {\n/* open\nlet y=2;\n}\n",
        "fn f() {\n/* open\n*/\nlet y=2;\n}\n",
        "fn f() {\nlet y=\"😃\";\n}\n",
    ] {
        let after = Rope::from(source);
        cache.invalidate(1);
        let got = cache
            .render(
                &after,
                0..after.len_lines(crate::desktop::editor::core::LineType::LF),
                || false,
            )
            .unwrap();
        let expected = SyntaxCache::new("rust", Limits::default())
            .render(
                &after,
                0..after.len_lines(crate::desktop::editor::core::LineType::LF),
                || false,
            )
            .unwrap();
        assert_eq!(got, expected);
    }
}
#[test]
fn checkpoint_replay_and_limits() {
    let text = Rope::from("let x = 123;\n".repeat(600));
    let limits = Limits {
        cached_lines: 8,
        cached_run_bytes: 1024,
        checkpoints: 3,
        checkpoint_stride: 8,
        ..Limits::default()
    };
    let mut cache = SyntaxCache::new("rust", limits);
    cache.render(&text, 500..520, || false).unwrap();
    let stats = cache.stats();
    assert!(stats.cached_lines <= 8);
    assert!(stats.cached_run_bytes <= 1024);
    assert!(stats.checkpoints <= 3);
    let got = cache.render(&text, 520..522, || false).unwrap();
    let expected = SyntaxCache::new("rust", Limits::default())
        .render(&text, 520..522, || false)
        .unwrap();
    assert_eq!(got, expected);
}
#[test]
fn cancelled_parse_and_giant_line_fallback() {
    let limits = Limits {
        max_line_bytes: 8,
        ..Limits::default()
    };
    let text = Rope::from("x".repeat(100_000));
    let mut cache = SyntaxCache::new("rust", limits);
    assert!(cache.render(&text, 0..1, || true).unwrap().is_empty());
    assert!(cache.render(&text, 0..1, || false).unwrap()[0].1.is_empty());
}
#[test]
fn service_replaces_stale_results_and_invalidates_suffix() {
    let service = SyntaxService::new("rust".into(), Limits::default()).unwrap();
    service.update(Rope::from("// old\n"), None);
    let _ = service.line(0);
    service.update(Rope::from("let s = \"fresh\";\n"), Some(0));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(runs) = service.line(0) {
            assert!(runs.iter().any(|r| r.token == Token::String));
            assert!(!runs.iter().any(|r| r.token == Token::Comment));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "worker failed: {:?}",
            service.error()
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Fresh colours for `row`, waiting on the worker.
fn fresh(service: &SyntaxService, row: usize) -> Arc<Vec<Run>> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(runs) = service.line(row) {
            return runs;
        }
        let error = service.error();
        assert!(Instant::now() < deadline, "worker failed: {error:?}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn edited_lines_keep_old_colours_until_new_ones_arrive() {
    let service = SyntaxService::new("rust".into(), Limits::default()).unwrap();
    service.update(Rope::from("let a = 1;\n// note\n"), None);
    let (first, comment) = (fresh(&service, 0), fresh(&service, 1));
    // A line added after the edited one: the comment moves down a row, and
    // the edited line keeps its own.
    service.update(Rope::from("let a = 1;\n\n// note\n"), Some(0));
    assert_eq!(service.colours(0), Some(first));
    assert_eq!(service.colours(2), Some(comment));
    // Removing it moves the comment back.
    service.update(Rope::from("let a = 1;\n// note\n"), Some(0));
    let comment = |runs: Arc<Vec<Run>>| runs.iter().any(|r| r.token == Token::Comment);
    assert!(service.colours(1).is_some_and(comment));
    assert!(comment(fresh(&service, 1)));
}

#[test]
fn many_editors_share_pool_and_latest_viewport_wins() {
    let services = (0..24)
        .map(|_| SyntaxService::new("rust".into(), Limits::default()).unwrap())
        .collect::<Vec<_>>();
    for service in &services {
        service.update(Rope::from("let x=42;\n".repeat(10_000)), None);
        service.viewport(9000..9064);
        service.viewport(0..8);
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    for service in &services {
        loop {
            if service.line(0).is_some() {
                break;
            }
            assert!(Instant::now() < deadline, "pooled worker starved");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
