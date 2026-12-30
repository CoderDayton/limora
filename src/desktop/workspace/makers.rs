//! Which agent made a worktree: the one whose transcript ran `git worktree
//! add` for its folder just before the folder appeared.
use crate::desktop::usage::rfc3339_ms;
use serde_json::Value;
use std::{
    fs::File,
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// One command can take this long before it reaches `git worktree add`.
const BEFORE: u64 = 10 * 60 * 1000;
/// The folder's time and the transcript's may disagree by this much.
const AFTER: u64 = 5 * 1000;
/// A stretch short enough to read through instead of halving again.
const CLOSE: u64 = 1 << 20;
/// The most read of one transcript.
const SPAN: u64 = 64 << 20;

const ADD: &[u8] = b"worktree add";
/// How agents mark a tool's call; its output is marked otherwise.
const CALLS: [&[u8]; 3] = [b"\"tool_use\"", b"function_call\"", b"tool_call\""];

fn has(line: &[u8], text: &[u8]) -> bool {
    at(line, text).is_some()
}

fn at(line: &[u8], text: &[u8]) -> Option<usize> {
    line.windows(text.len()).position(|window| window == text)
}

fn time_of(line: &[u8]) -> Option<u64> {
    const KEY: &[u8] = b"\"timestamp\":\"";
    let rest = &line[at(line, KEY)? + KEY.len()..];
    let end = rest.iter().position(|&byte| byte == b'"')?;
    rfc3339_ms(std::str::from_utf8(&rest[..end]).ok()?)
}

/// The start of a line at or before the first one written since `from`.
/// Lines are in time order, so this halves the file rather than read it.
fn since(file: &mut BufReader<File>, length: u64, from: u64) -> std::io::Result<u64> {
    let (mut low, mut high) = (0, length);
    let mut line = Vec::new();
    while high - low > CLOSE {
        let middle = low + (high - low) / 2;
        file.seek(SeekFrom::Start(middle))?;
        line.clear();
        let mut place = middle + file.read_until(b'\n', &mut line)? as u64;
        let mut earlier = None;
        while place < high {
            line.clear();
            let read = file.read_until(b'\n', &mut line)? as u64;
            if read == 0 {
                break;
            }
            if let Some(time) = time_of(&line) {
                earlier = (time < from).then_some(place);
                break;
            }
            place += read;
        }
        match earlier {
            Some(place) => low = place,
            None => high = middle,
        }
    }
    Ok(low)
}

fn search(transcript: &Path, folder: &str, made: u64) -> std::io::Result<Option<u64>> {
    let from = made.saturating_sub(BEFORE);
    let file = File::open(transcript)?;
    let length = file.metadata()?.len();
    let mut file = BufReader::new(file);
    let start = since(&mut file, length, from)?;
    file.seek(SeekFrom::Start(start))?;
    let (mut line, mut read, mut found) = (Vec::new(), 0, None);
    while read < SPAN {
        line.clear();
        let length = file.read_until(b'\n', &mut line)? as u64;
        if length == 0 {
            break;
        }
        read += length;
        let Some(time) = time_of(&line) else {
            continue;
        };
        if time > made + AFTER {
            break;
        }
        let adds = time >= from
            && has(&line, ADD)
            && has(&line, folder.as_bytes())
            && CALLS.iter().any(|call| has(&line, call));
        if adds {
            // The line's own time, not one inside the command.
            let own = serde_json::from_slice::<Value>(&line)
                .ok()
                .and_then(|line| rfc3339_ms(line["timestamp"].as_str()?));
            found = own.filter(|&own| own <= made + AFTER).or(found);
        }
    }
    Ok(found)
}

/// The transcript and those of the subagents it started.
fn transcripts(main: &Path, made: u64) -> Vec<PathBuf> {
    let since = UNIX_EPOCH + Duration::from_millis(made.saturating_sub(BEFORE));
    let subagents = std::fs::read_dir(main.with_extension("").join("subagents"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .metadata()
                .and_then(|meta| meta.modified())
                .is_ok_and(|at| at >= since)
        })
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "jsonl"));
    std::iter::once(main.to_owned()).chain(subagents).collect()
}

/// When the agent writing `transcript` ran the command that made `worktree`
/// at `made`; none when it did not.
pub(super) fn added(transcript: &Path, worktree: &Path, made: SystemTime) -> Option<u64> {
    let folder = worktree.file_name()?.to_str()?;
    let made = made.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
    transcripts(transcript, made)
        .iter()
        .filter_map(|transcript| search(transcript, folder, made).ok().flatten())
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn time(minute: u64, second: u64) -> String {
        format!(
            "2026-12-30T{:02}:{:02}:{second:02}.000Z",
            minute / 60,
            minute % 60
        )
    }

    fn call(at: &str, command: &str) -> String {
        json!({ "message": { "content": [{ "type": "tool_use", "input": { "command": command } }] },
            "timestamp": at })
        .to_string()
    }

    fn made(minute: u64, second: u64) -> SystemTime {
        let at = rfc3339_ms(&time(minute, second)).expect("a time");
        UNIX_EPOCH + Duration::from_millis(at)
    }

    fn write(lines: &[String]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().expect("a transcript");
        std::fs::write(file.path(), lines.join("\n") + "\n").expect("written");
        file
    }

    #[test]
    fn the_command_just_before_the_folder_made_it() {
        let worktree = Path::new("/tmp/pad/band");
        let result = json!({ "message": { "content": [{ "type": "tool_result",
            "content": "git worktree add /tmp/pad/band" }] }, "timestamp": time(60, 1) });
        let file = write(&[
            call(&time(20, 0), "git worktree add /tmp/pad/band"),
            call(
                &time(60, 0),
                "S=/tmp/pad; git -C r worktree add $S/band main",
            ),
            result.to_string(),
        ]);
        let ran = rfc3339_ms(&time(60, 0));
        assert_eq!(added(file.path(), worktree, made(60, 2)), ran);
        assert_eq!(
            added(file.path(), worktree, made(90, 0)),
            None,
            "too long before the folder appeared"
        );
        assert_eq!(
            added(file.path(), Path::new("/tmp/pad/wt"), made(60, 2)),
            None
        );
        let told = write(&[result.to_string()]);
        assert_eq!(
            added(told.path(), worktree, made(60, 2)),
            None,
            "a mention in some output made nothing"
        );
    }

    #[test]
    fn a_long_transcript_is_searched_around_the_folders_time() {
        let filler = "x".repeat(16 * 1024);
        let mut lines: Vec<String> = (0..600)
            .flat_map(|minute| {
                [
                    json!({ "summary": "no time here" }).to_string(),
                    call(&time(minute, 0), &filler),
                ]
            })
            .collect();
        lines.insert(601, call(&time(300, 0), "git worktree add ../band"));
        let file = write(&lines);
        assert!(file.as_file().metadata().expect("its size").len() > 8 * CLOSE);
        let worktree = Path::new("/tmp/band");
        assert_eq!(
            added(file.path(), worktree, made(300, 3)),
            rfc3339_ms(&time(300, 0))
        );
        assert_eq!(added(file.path(), worktree, made(500, 3)), None);
    }

    #[test]
    fn a_subagents_command_counts_for_its_agent() {
        let dir = tempfile::tempdir().expect("a folder");
        let main = dir.path().join("talk.jsonl");
        std::fs::write(&main, call(&time(60, 0), "ls")).expect("written");
        let subagents = dir.path().join("talk/subagents");
        std::fs::create_dir_all(&subagents).expect("a folder");
        let line = call(&time(60, 0), "git worktree add /tmp/band");
        std::fs::write(subagents.join("agent-1.jsonl"), line).expect("written");
        assert_eq!(
            added(&main, Path::new("/tmp/band"), made(60, 1)),
            rfc3339_ms(&time(60, 0))
        );
    }
}
