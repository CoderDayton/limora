use anyhow::{Result, ensure};

/// Check a program's output byte for byte; an error shows the first difference.
///
/// macOS repeats the `\r` it puts before a `\n` when its terminal queue fills
/// up between the two (`ttyoutput` in XNU), so there a repeated one counts
/// as one.
pub fn same_output(actual: &[u8], expected: &[u8]) -> Result<()> {
    let mut actual = actual.to_vec();
    if cfg!(target_os = "macos") {
        actual.dedup_by(|next, previous| *next == b'\r' && *previous == b'\r');
    }
    let at = actual
        .iter()
        .zip(expected)
        .take_while(|(actual, expected)| actual == expected)
        .count();
    let near = |bytes: &[u8]| {
        let end = bytes.len().min(at + 40);
        String::from_utf8_lossy(&bytes[at.saturating_sub(20)..end]).into_owned()
    };
    ensure!(
        actual == expected,
        "output differs at byte {at}: {:?} instead of {:?} ({} bytes instead of {})",
        near(&actual),
        near(expected),
        actual.len(),
        expected.len()
    );
    Ok(())
}
