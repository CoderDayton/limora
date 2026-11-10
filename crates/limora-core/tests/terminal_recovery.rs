use anyhow::Result;
use limora_core::terminal::{Engine, Event, Size};

fn compare(left: &Engine, right: &Engine) -> Result<()> {
    assert_eq!(left.view()?, right.view()?);
    assert_eq!(left.comparison_state()?, right.comparison_state()?);
    Ok(())
}

#[test]
fn snapshots_resume_at_every_byte_boundary() -> Result<()> {
    // Cuts inside UTF-8, OSC, CSI, an active hyperlink, and an alternate
    // screen must preserve parser state as well as currently visible cells.
    let fixture = concat!(
        "primary\r\nred: \x1b[31m彩色🙂\x1b[0m",
        "\x1b]2;Limora recovery\x07",
        "\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\",
        "\x1b7\x1b[?2004h\x1b[?25l",
        "\x1b[?1049halt\x1b[2;3H\x1b[1;34mworking",
        "\x1b[?1049l\x1b8!"
    )
    .as_bytes();
    let suffix = b"\r\nnext\x1b[?1049hcheck\x1b[?1049l\x1b8\tend";
    for cut in 0..=fixture.len() {
        let mut uninterrupted = Engine::new(Size::new(30, 5)?)?;
        if cut > 0 {
            uninterrupted.apply(&Event::Output(fixture[..cut].to_vec()))?;
        }
        let bytes = uninterrupted.snapshot()?;
        let mut restored = Engine::restore(&bytes)?;
        compare(&uninterrupted, &restored)?;
        for bytes in [&fixture[cut..], suffix.as_slice()] {
            if !bytes.is_empty() {
                let event = Event::Output(bytes.to_vec());
                uninterrupted.apply(&event)?;
                restored.apply(&event)?;
                compare(&uninterrupted, &restored)?;
            }
        }
        // A restored mid-sequence terminal must remain snapshot-capable.
        Engine::restore(&restored.snapshot()?)?;
    }
    Ok(())
}

#[test]
fn scrollback_resize_palette_and_modes_survive_a_snapshot() -> Result<()> {
    let mut original = Engine::new(Size::new(12, 3)?)?;
    for number in 0..40 {
        original.apply(&Event::Output(format!("line {number}\r\n").into_bytes()))?;
    }
    original.apply(&Event::Output(
        b"\x1b]4;1;rgb:12/34/56\x07\x1b[?2004h\x1b[2;3r\x1b7".to_vec(),
    ))?;
    let mut restored = Engine::restore(&original.snapshot()?)?;
    for event in [
        Event::Resize(Size::new(20, 8)?),
        Event::Output(b"\x1b8\tresumed\r\n\x1b[?1049hother".to_vec()),
        Event::Resize(Size::new(10, 4)?),
        Event::Output(b"\x1b[?1049l\r\nback".to_vec()),
    ] {
        original.apply(&event)?;
        restored.apply(&event)?;
        compare(&original, &restored)?;
    }
    assert!(original.view()?.text.contains("line 0"), "history was lost");
    Ok(())
}

#[test]
fn truncated_and_corrupt_snapshots_are_rejected() -> Result<()> {
    let mut engine = Engine::new(Size::new(20, 4)?)?;
    engine.apply(&Event::Output(b"persist me".to_vec()))?;
    let bytes = engine.snapshot()?;
    assert!(Engine::restore(&bytes[..bytes.len() - 1]).is_err());
    let mut corrupted = bytes;
    let middle = corrupted.len() / 2;
    corrupted[middle] ^= 0xff;
    assert!(Engine::restore(&corrupted).is_err());
    Ok(())
}

#[test]
fn restore_rejects_snapshots_that_bypass_dimension_validation() -> Result<()> {
    // Model a snapshot produced before Limora enforced the bound. Go directly
    // through Ghostty so the test does not depend on accepting invalid sizes.
    let terminal = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
        cols: 132,
        rows: 10_000,
        ..Default::default()
    })?;
    let bytes = ghostty_vt::snapshot::encode(&terminal)?;
    let error = Engine::restore(&bytes)
        .err()
        .expect("accepted oversized snapshot");
    assert!(error.to_string().contains("1,000,000-cell limit"));
    Ok(())
}
