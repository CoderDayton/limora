//! Opening files with the editor command from Sidebar & files.
use std::path::Path;

/// `template` with `$EDITOR`, `{file}`, `{line}` and `{column}` filled in,
/// split into words; `None` when it names no program.
pub(super) fn editor_command(
    template: &str,
    path: &Path,
    line: Option<u32>,
    column: Option<u32>,
) -> Option<Vec<String>> {
    let editor = std::env::var("EDITOR").unwrap_or_default();
    let file = path.to_string_lossy();
    let (line, column) = (
        line.unwrap_or(1).to_string(),
        column.unwrap_or(1).to_string(),
    );
    // `$EDITOR` may carry its own arguments, as in `code --wait`, so it is
    // expanded before splitting; `{file}` after, so paths keep their spaces.
    let mut words: Vec<String> = template
        .replace("$EDITOR", &editor)
        .split_whitespace()
        .map(|word| {
            word.replace("{file}", &file)
                .replace("{line}", &line)
                .replace("{column}", &column)
        })
        .filter(|word| !word.is_empty())
        .collect();
    // Without {file} the path goes last.
    if !template.contains("{file}") && !words.is_empty() {
        words.push(file.into_owned());
    }
    (!words.is_empty()).then_some(words)
}

/// Open `path` in the editor. `Ok(false)` when no editor is set, so the
/// caller opens it with the system's default app instead.
pub(super) fn in_editor(
    template: &str,
    path: &Path,
    line: Option<u32>,
    column: Option<u32>,
) -> Result<bool, String> {
    let Some(command) = editor_command(template, path, line, column) else {
        return Ok(false);
    };
    let (program, args) = command.split_first().ok_or("no editor program")?;
    std::process::Command::new(program)
        .args(args)
        .current_dir(path.parent().unwrap_or(path))
        .spawn()
        .map(|_| true)
        .map_err(|error| format!("{program} did not start: {error}"))
}

#[cfg(test)]
mod tests {
    use super::editor_command;
    use std::path::Path;

    #[test]
    fn the_editor_command_fills_in_the_file_and_position() {
        let path = Path::new("/src/main.rs");
        assert_eq!(
            editor_command("code -g {file}:{line}:{column}", path, Some(12), Some(4)).unwrap(),
            ["code", "-g", "/src/main.rs:12:4"]
        );
        assert_eq!(
            editor_command("zed", path, None, None).unwrap(),
            ["zed", "/src/main.rs"]
        );
        assert!(editor_command("   ", path, None, None).is_none());
    }
}
