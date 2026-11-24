//! Finding files under a folder, by name or by what is in them, narrowed by
//! include and exclude globs. The text matches as the editor's find does:
//! case, whole word and regex are switches.
use crate::desktop::editor::core::search::{Matcher, SearchOptions};
use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
};

/// Most matches kept; more would only bury the useful ones.
pub const MAX_HITS: usize = 200;
/// Most files looked at, so a huge tree cannot stall a search.
const MAX_FILES: usize = 50_000;
/// Larger files are not searched for contents.
const MAX_BYTES: u64 = 1 << 20;
/// Folders never searched: not the user's files.
const SKIPPED: [&str; 5] = [".git", "target", "node_modules", "venv", ".venv"];
/// How much of a matching line is kept, and how much of it may come first.
const SNIPPET: usize = 90;
const LEAD: usize = 24;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Paths that contain the text.
    #[default]
    Names,
    /// Lines that contain the text.
    Contents,
}

/// What to look for. `include` and `exclude` are comma-separated globs on
/// paths from the searched folder; a blank `include` allows everything.
#[derive(Clone, Debug, Default)]
pub struct Query {
    pub mode: Mode,
    pub text: String,
    pub options: SearchOptions,
    pub include: String,
    pub exclude: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    pub name: String,
    /// The folder holding the file, relative to the searched root.
    pub folder: String,
    /// The matching line's number and its text, for a contents search.
    pub line: Option<(usize, String)>,
    /// Original matching columns, 1-based characters; independent of the snippet.
    pub columns: Option<Range<u32>>,
}

/// The query's text compiled with its switches; `None` for blank text, the
/// reason for a bad pattern.
pub fn matcher(query: &Query) -> Result<Option<Matcher>, String> {
    Matcher::new(query.text.trim(), query.options)
}

/// Matches for `query` under `root`; none for blank text or a bad pattern.
pub fn search(root: &Path, query: &Query) -> Vec<Hit> {
    let Ok(Some(text)) = matcher(query) else {
        return Vec::new();
    };
    let text = &text;
    let mut hits = Vec::new();
    let mut full = false;
    walk(root, query, |_, path, name| {
        hits.extend(file_hits(root, path, name, query.mode, text));
        full = hits.len() >= MAX_HITS && query.mode == Mode::Contents;
        !full
    });
    if full {
        hits.truncate(MAX_HITS);
        return hits;
    }
    finish(hits, query.mode, text)
}

/// A number that changes when a file `query` would search is added,
/// removed, resized or written: its path, size and time. Cheaper than the
/// search, so a search runs again only when this moves.
pub fn stamp(root: &Path, query: &Query) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    walk(root, query, |entry, path, _| {
        path.hash(&mut hasher);
        // A name search does not read the files, so only paths matter.
        if query.mode == Mode::Contents
            && let Ok(meta) = entry.metadata()
        {
            meta.len().hash(&mut hasher);
            meta.modified().ok().hash(&mut hasher);
        }
        true
    });
    hasher.finish()
}

/// Visit the files under `root` that `query`'s globs allow, in path order,
/// up to [`MAX_FILES`]; `visit` returns false to stop.
fn walk(root: &Path, query: &Query, mut visit: impl FnMut(&fs::DirEntry, PathBuf, String) -> bool) {
    let (include, exclude) = (globs(&query.include), globs(&query.exclude));
    let allowed = |relative: &str| {
        (include.is_empty() || any_match(&include, relative)) && !any_match(&exclude, relative)
    };
    let mut scanned = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let mut children: Vec<_> = fs::read_dir(&directory)
            .into_iter()
            .flatten()
            .flatten()
            .collect();
        // Reversed, so the stack pops them in name order.
        children.sort_by_key(|entry| std::cmp::Reverse(entry.file_name()));
        for entry in children {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let relative = relative(root, &path);
            if kind.is_dir() {
                // Include globs name files, so only excludes prune folders.
                if !SKIPPED.contains(&name.as_str()) && !any_match(&exclude, &relative) {
                    stack.push(path);
                }
                continue;
            }
            if !kind.is_file() || !allowed(&relative) {
                continue;
            }
            scanned += 1;
            if scanned > MAX_FILES || !visit(&entry, path, name) {
                return;
            }
        }
    }
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

/// The matches in one file: itself for a name search, its lines otherwise.
fn file_hits(root: &Path, path: PathBuf, name: String, mode: Mode, text: &Matcher) -> Vec<Hit> {
    let folder = path
        .parent()
        .map(|parent| relative(root, parent))
        .unwrap_or_default();
    let hit = |line, columns| Hit {
        path: path.clone(),
        name: name.clone(),
        folder: folder.clone(),
        line,
        columns,
    };
    match mode {
        Mode::Names => {
            let shown = Path::new(&folder).join(&name);
            if text.first(&shown.to_string_lossy()).is_some() {
                vec![hit(None, None)]
            } else {
                Vec::new()
            }
        }
        Mode::Contents => matching_lines(&path, text)
            .into_iter()
            .map(|(number, snippet, columns)| hit(Some((number, snippet)), Some(columns)))
            .collect(),
    }
}

/// Names that match in the file's own name come before ones matching only in
/// its folders; each group stays in path order.
fn finish(mut hits: Vec<Hit>, mode: Mode, text: &Matcher) -> Vec<Hit> {
    if mode == Mode::Names {
        hits.sort_by_key(|hit| text.first(&hit.name).is_none());
    }
    hits.truncate(MAX_HITS);
    hits
}

/// Up to a few lines of a text file matching `text`, numbered from 1, each
/// cut down to a snippet around the match. Binary, huge and unreadable files
/// have none.
fn matching_lines(path: &Path, text: &Matcher) -> Vec<(usize, String, Range<u32>)> {
    const PER_FILE: usize = 5;
    let Ok(meta) = fs::metadata(path) else {
        return Vec::new();
    };
    if meta.len() > MAX_BYTES {
        return Vec::new();
    }
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    if bytes.iter().take(8000).any(|byte| *byte == 0) {
        return Vec::new();
    }
    let Ok(content) = String::from_utf8(bytes) else {
        return Vec::new();
    };
    content
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let found = text.first(line)?;
            let start = line[..found.start].chars().count() as u32 + 1;
            let end = start + line[found.start..found.end].chars().count() as u32;
            Some((index + 1, snippet(line.trim(), text), start..end))
        })
        .take(PER_FILE)
        .collect()
}

/// `line` cut to a window that keeps the first match in view.
fn snippet(line: &str, text: &Matcher) -> String {
    let at = text
        .first(line)
        .map_or(0, |found| line[..found.start].chars().count());
    let skip = at.saturating_sub(LEAD);
    let chars: Vec<char> = line.chars().skip(skip).collect();
    let kept: String = chars.iter().take(SNIPPET).collect();
    format!(
        "{}{kept}{}",
        if skip > 0 { "…" } else { "" },
        if chars.len() > SNIPPET { "…" } else { "" }
    )
}

/// Where `text` first matches in `line`, as byte offsets into `line`.
pub fn highlight(line: &str, text: &Matcher) -> Option<(usize, usize)> {
    text.first(line).map(|found| (found.start, found.end))
}

fn globs(list: &str) -> Vec<String> {
    list.split(',')
        .map(|pattern| pattern.trim().trim_start_matches("./").to_lowercase())
        .filter(|pattern| !pattern.is_empty())
        .collect()
}

/// Whether any glob matches `relative` or one of the folders above it.
fn any_match(patterns: &[String], relative: &str) -> bool {
    let relative = relative.to_lowercase();
    patterns.iter().any(|pattern| {
        // A bare name matches at any depth, like `*.ts` or `dist`.
        let pattern = if pattern.contains('/') {
            pattern.clone()
        } else {
            format!("**/{pattern}")
        };
        let mut upto = 0;
        loop {
            let end = relative[upto..]
                .find('/')
                .map_or(relative.len(), |slash| upto + slash);
            if glob(pattern.as_bytes(), &relative.as_bytes()[..end]) {
                return true;
            }
            if end == relative.len() {
                return false;
            }
            upto = end + 1;
        }
    })
}

/// Glob matching: `*` within a name, `**` across folders, `?` one character.
fn glob(pattern: &[u8], text: &[u8]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some((b'*', _)) if pattern.starts_with(b"**") => {
            let rest = pattern[2..].strip_prefix(b"/").unwrap_or(&pattern[2..]);
            let folders = pattern[2..].starts_with(b"/");
            (0..=text.len())
                .any(|at| (!folders || at == 0 || text[at - 1] == b'/') && glob(rest, &text[at..]))
        }
        Some((b'*', rest)) => (0..=text.len())
            .take_while(|at| !text[..*at].contains(&b'/'))
            .any(|at| glob(rest, &text[at..])),
        Some((b'?', rest)) => text.first().is_some_and(|c| *c != b'/') && glob(rest, &text[1..]),
        Some((c, rest)) => text.first() == Some(c) && glob(rest, &text[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> tempfile::TempDir {
        let root = tempfile::tempdir().expect("temp dir");
        for (path, text) in [
            ("src/main.rs", "fn main() {\n    println!(\"Hello\");\n}\n"),
            ("src/lib/hello.rs", "pub fn hi() {}\n"),
            ("README.md", "hello world\n"),
            ("target/debug/hello.rs", "hello\n"),
            (".git/config", "hello\n"),
        ] {
            let path = root.path().join(path);
            fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            fs::write(path, text).expect("file");
        }
        fs::write(root.path().join("blob.bin"), b"hello\0\0\0").expect("binary");
        root
    }

    fn query(mode: Mode, text: &str) -> Query {
        Query {
            mode,
            text: text.into(),
            ..Query::default()
        }
    }

    #[test]
    fn the_stamp_moves_when_a_searched_file_changes_and_not_otherwise() {
        let root = tree();
        let all = query(Mode::Contents, "hello");
        let first = stamp(root.path(), &all);
        assert_eq!(stamp(root.path(), &all), first);
        // Build output is never searched, so it never moves the stamp.
        fs::write(root.path().join("target/debug/hello.rs"), "changed\n").expect("write");
        assert_eq!(stamp(root.path(), &all), first);
        fs::write(root.path().join("README.md"), "hello there, world\n").expect("write");
        let written = stamp(root.path(), &all);
        assert_ne!(written, first);
        fs::write(root.path().join("src/new.rs"), "x\n").expect("write");
        assert_ne!(stamp(root.path(), &all), written);
    }

    #[test]
    fn names_match_paths_and_put_file_name_hits_first() {
        let root = tree();
        let hits = search(root.path(), &query(Mode::Names, "HELLO"));
        let found: Vec<_> = hits.iter().map(|hit| hit.name.as_str()).collect();
        assert_eq!(found, ["hello.rs"]);
        let by_folder = search(root.path(), &query(Mode::Names, "lib"));
        assert_eq!(by_folder[0].folder, "src/lib");
    }

    #[test]
    fn contents_find_numbered_lines_and_skip_binaries_and_build_output() {
        let root = tree();
        let hits = search(root.path(), &query(Mode::Contents, "hello"));
        let mut found: Vec<_> = hits
            .iter()
            .map(|hit| (hit.name.as_str(), hit.line.clone().expect("line").0))
            .collect();
        found.sort();
        assert_eq!(found, [("README.md", 1), ("main.rs", 2)]);
    }

    #[test]
    fn contents_keep_original_character_columns_when_snippets_are_trimmed() {
        let root = tempfile::tempdir().unwrap();
        let line = format!("    {}éNeedle tail", "界".repeat(60));
        fs::write(
            root.path().join("match.txt"),
            format!("first\r\n{line}\r\n"),
        )
        .unwrap();
        let mut q = query(Mode::Contents, "éN[a-z]+");
        q.options.regex = true;
        let hits = search(root.path(), &q);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].columns, Some(65..72));
        let (number, snippet) = hits[0].line.as_ref().unwrap();
        assert_eq!(*number, 2);
        assert!(snippet.starts_with('…'));
        assert!(snippet.contains("éNeedle"));
        let names = search(root.path(), &query(Mode::Names, "match"));
        assert!(names[0].line.is_none() && names[0].columns.is_none());
    }

    #[test]
    fn a_blank_query_finds_nothing() {
        let root = tree();
        assert!(search(root.path(), &query(Mode::Names, "  ")).is_empty());
    }

    #[test]
    fn include_and_exclude_globs_narrow_the_search() {
        let root = tree();
        let with = |include: &str, exclude: &str| {
            let mut q = query(Mode::Contents, "hello");
            (q.include, q.exclude) = (include.into(), exclude.into());
            let mut names: Vec<_> = search(root.path(), &q)
                .into_iter()
                .map(|hit| hit.name)
                .collect();
            names.sort();
            names
        };
        assert_eq!(with("*.md", ""), ["README.md"]);
        assert_eq!(with("src/**", ""), ["main.rs"]);
        assert_eq!(with("", "*.md"), ["main.rs"]);
        assert_eq!(with("*.rs, *.md", "src"), ["README.md"]);
    }

    #[test]
    fn globs_follow_path_rules() {
        assert!(glob(b"*.ts", b"a.ts"));
        assert!(!glob(b"*.ts", b"dir/a.ts"));
        assert!(glob(b"**/*.ts", b"dir/sub/a.ts"));
        assert!(glob(b"**/*.ts", b"a.ts"));
        assert!(!glob(b"**/b", b"ab"));
        assert!(glob(b"a?c", b"abc"));
    }

    #[test]
    fn snippets_keep_the_match_in_view() {
        let needle = Matcher::new("needle", SearchOptions::default())
            .unwrap()
            .unwrap();
        let line = format!("{}needle{}", "x".repeat(60), "y".repeat(80));
        let cut = snippet(&line, &needle);
        assert!(cut.starts_with('…') && cut.ends_with('…') && cut.contains("needle"));
        let hello = Matcher::new("hello", SearchOptions::default())
            .unwrap()
            .unwrap();
        assert_eq!(highlight("Say HELLO", &hello), Some((4, 9)));
    }

    #[test]
    fn switches_narrow_contents_and_bad_patterns_find_nothing() {
        let root = tree();
        let with = |text: &str, options: SearchOptions| {
            let mut q = query(Mode::Contents, text);
            q.options = options;
            let mut names: Vec<_> = search(root.path(), &q)
                .into_iter()
                .map(|hit| hit.name)
                .collect();
            names.sort();
            names
        };
        let case = SearchOptions {
            case: true,
            ..Default::default()
        };
        assert_eq!(with("Hello", case), ["main.rs"]);
        let regex = SearchOptions {
            regex: true,
            ..Default::default()
        };
        assert_eq!(with("^hello", regex), ["README.md"]);
        let word = SearchOptions {
            word: true,
            ..Default::default()
        };
        assert_eq!(with("hell", word), Vec::<String>::new());
        assert!(
            matcher(&Query {
                text: "(".into(),
                options: regex,
                ..Query::default()
            })
            .is_err()
        );
        assert!(with("(", regex).is_empty());
    }
}
