use crate::{
    diff::{self, Body, Source},
    fixture::{self, Repo},
    log, repo, status, summary,
};
use std::path::Path;

fn state(dir: &Path) -> Vec<String> {
    let top = repo::toplevel(dir).unwrap_or_default();
    let rel = |path: &Path| {
        path.strip_prefix(&top)
            .unwrap_or(path)
            .display()
            .to_string()
    };
    let mut out = Vec::new();
    let view = status::status(dir, true).view();
    out.push(format!("status {:?} lines {:?}", view.0, view.1));
    for (label, list) in [
        ("badge", &view.2),
        ("staged", &view.3),
        ("unstaged", &view.4),
    ] {
        out.extend(
            list.iter()
                .map(|(path, badge)| format!("{label} {} {badge:?}", rel(path))),
        );
    }
    out.extend(view.5.iter().map(|path| format!("ignored {}", rel(path))));
    out.push(space(dir));
    for blind in [false, true] {
        let label = if blind { "diff -w" } else { "diff" };
        out.extend(files(dir, &Source::Uncommitted, blind, label));
    }
    out
}

fn space(dir: &Path) -> String {
    let head = gix::discover(dir)
        .ok()
        .and_then(|repo| Some(repo.head_id().ok()?.to_string()))
        .unwrap_or_default();
    let Some(summary) = summary::summary(dir) else {
        return "summary none".to_owned();
    };
    let branch = summary.branch.unwrap_or_default();
    let branch = if !branch.is_empty() && head.starts_with(&branch) {
        "<detached>".to_owned()
    } else {
        branch
    };
    format!(
        "summary {branch} files {} +{} -{} stashes {} ahead {} behind {}",
        summary.files,
        summary.added,
        summary.removed,
        summary.stashes,
        summary.ahead,
        summary.behind
    )
}

fn history(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for commit in log::log(dir, log::PAGE) {
        assert!(
            diff::in_history(dir, &commit.id),
            "{} is in history",
            commit.summary
        );
        let refs: Vec<_> = commit
            .refs
            .iter()
            .map(|r| format!("{}:{:?}", r.name, r.kind))
            .collect();
        out.push(format!(
            "commit {:?} merge {} unpushed {} +{} -{} refs {refs:?}",
            commit.summary, commit.merge, commit.unpushed, commit.added, commit.removed
        ));
        let source = Source::Commit(commit.id.clone());
        out.extend(files(dir, &source, false, "  file"));
    }
    out
}

fn files(dir: &Path, source: &Source, blind: bool, label: &str) -> Vec<String> {
    let changes = diff::read(dir, source, blind).expect("a diff");
    let mut out = vec![format!("{label} more {}", changes.more)];
    for file in changes.files {
        let from = file
            .renamed_from
            .map(|from| format!(" from {from}"))
            .unwrap_or_default();
        let body = match file.body {
            Body::Lines(lines) => format!("lines {}", lines.len()),
            other => format!("{other:?}"),
        };
        out.push(format!(
            "{label} {} {:?} +{} -{}{from} {body}",
            file.name, file.badge, file.added, file.removed
        ));
    }
    out
}

fn body(dir: &Path, blind: bool, name: &str) -> Vec<String> {
    let changes = diff::read(dir, &Source::Uncommitted, blind).expect("a diff");
    let mut out = Vec::new();
    for file in changes.files.into_iter().filter(|file| file.name == name) {
        out.push(format!(
            "{:?} +{} -{}",
            file.badge, file.added, file.removed
        ));
        if let Body::Lines(lines) = file.body {
            out.extend(lines.into_iter().map(|line| {
                format!(
                    "{:?} {:?} {:?} {:?}",
                    line.kind, line.old, line.new, line.text
                )
            }));
        }
    }
    out
}

#[track_caller]
fn check(actual: Vec<String>, expected: &[&str]) {
    assert_eq!(actual, expected);
}

fn lines(count: usize, tag: &str) -> String {
    (0..count).map(|at| format!("{tag} line {at}\n")).collect()
}

fn worktree_changes() -> Repo {
    let repo = Repo::init("main");
    repo.commit(
        "first",
        &[
            (".gitignore", Some("target/\n*.log\n")),
            ("a.txt", Some("1\n2\n3\n4\n5\n")),
            ("b.txt", Some("b\n")),
            ("del.txt", Some("gone\n")),
            ("keep.txt", Some("kept on disk\n")),
            ("ws.txt", Some("let a = 1;\nlet b = 2;\n")),
            ("eof.txt", Some("a\nb")),
            ("old_name.txt", Some(&lines(12, "renamed"))),
            ("moved.txt", Some(&lines(9, "moved"))),
            ("sub/x.txt", Some("x\ny\n")),
        ],
    );
    repo.write("bin.dat", "a\0b\0c");
    repo.git(&["add", "bin.dat"]);
    repo.git(&["commit", "-q", "-m", "binary"]);
    repo.write(".gitignore", "target/\n*.log\n/assets/\n/models/\n");
    repo.write("assets/keep.txt", "kept\n");
    repo.write("assets/deep/tracked.txt", "tracked\n");
    repo.write("models/loras/put_here", "\n");
    repo.git(&["add", "-f", ".gitignore", "assets", "models"]);
    repo.git(&["commit", "-q", "-m", "tracked inside ignored folders"]);
    repo.write("assets/big.bin", "big\n");
    repo.write("assets/deep/more.bin", "more\n");
    repo.write("assets/cache/x", "x\n");
    std::fs::create_dir_all(repo.top.join("assets/empty")).expect("an empty folder");
    std::fs::create_dir_all(repo.top.join("plain/empty/nested")).expect("empty folders");
    std::fs::remove_file(repo.top.join("models/loras/put_here")).expect("put_here removed");
    repo.write("models/loras/a.bin", "a\n");
    repo.write("models/loras/recipes/r.txt", "r\n");
    repo.write("models/other/o.bin", "o\n");
    repo.write("a.txt", "1\ntwo\n3\n5\nsix\n");
    repo.write("b.txt", "b\nstaged\n");
    repo.git(&["add", "b.txt"]);
    repo.write("b.txt", "b\nstaged\nthen more\n");
    repo.git(&["rm", "-q", "--cached", "keep.txt"]);
    std::fs::remove_file(repo.top.join("del.txt")).expect("del.txt removed");
    repo.write("new.txt", "new\nfile\n");
    repo.write("newdir/one.txt", "one\n");
    repo.write("newdir/two.txt", "two\n");
    repo.write("target/out/built", "built\n");
    repo.write("x.log", "log\n");
    repo.git(&["mv", "old_name.txt", "new_name.txt"]);
    std::fs::remove_file(repo.top.join("moved.txt")).expect("moved.txt removed");
    repo.write("elsewhere/moved.txt", &lines(9, "moved"));
    repo.write("bin.dat", "a\0b\0d");
    repo.write("ws.txt", "let  a = 1;\nlet b =\t2;\n");
    repo.write("eof.txt", "a\nb\nc");
    repo.write("sub/x.txt", "x\nY\n");
    repo
}

#[test]
fn worktree_changes_are_read() {
    let repo = worktree_changes();
    check(
        state(&repo.top),
        &[
            "status (true, 14, 3, 9, 4, 0) lines ((13, 13), (11, 17))",
            "badge a.txt Modified",
            "badge b.txt Modified",
            "badge bin.dat Modified",
            "badge del.txt Deleted",
            "badge elsewhere Untracked",
            "badge eof.txt Modified",
            "badge keep.txt Untracked",
            "badge models/loras/put_here Deleted",
            "badge moved.txt Deleted",
            "badge new.txt Untracked",
            "badge newdir Untracked",
            "badge old_name.txt Added",
            "badge sub/x.txt Modified",
            "badge ws.txt Modified",
            "staged b.txt Modified",
            "staged keep.txt Deleted",
            "staged old_name.txt Modified",
            "unstaged a.txt Modified",
            "unstaged b.txt Modified",
            "unstaged bin.dat Modified",
            "unstaged del.txt Deleted",
            "unstaged elsewhere Untracked",
            "unstaged eof.txt Modified",
            "unstaged keep.txt Untracked",
            "unstaged models/loras/put_here Deleted",
            "unstaged moved.txt Deleted",
            "unstaged new.txt Untracked",
            "unstaged newdir Untracked",
            "unstaged sub/x.txt Modified",
            "unstaged ws.txt Modified",
            "ignored assets/cache",
            "ignored assets/empty",
            "ignored models/loras/recipes",
            "ignored models/other",
            "ignored plain",
            "ignored target",
            "ignored x.log",
            "summary main files 12 +21 -30 stashes 0 ahead 0 behind 0",
            "diff more 0",
            "diff a.txt Modified +2 -2 lines 7",
            "diff b.txt Modified +2 -0 lines 3",
            "diff bin.dat Modified +0 -0 Binary",
            "diff del.txt Deleted +0 -1 lines 1",
            "diff elsewhere/moved.txt Modified +0 -0 from moved.txt lines 0",
            "diff eof.txt Modified +2 -1 lines 4",
            "diff keep.txt Deleted +0 -1 lines 1",
            "diff models/loras/put_here Deleted +0 -1 lines 1",
            "diff new.txt Added +2 -0 lines 2",
            "diff new_name.txt Modified +0 -0 from old_name.txt lines 0",
            "diff newdir/one.txt Added +1 -0 lines 1",
            "diff newdir/two.txt Added +1 -0 lines 1",
            "diff sub/x.txt Modified +1 -1 lines 3",
            "diff ws.txt Modified +2 -2 lines 4",
            "diff -w more 0",
            "diff -w a.txt Modified +2 -2 lines 7",
            "diff -w b.txt Modified +2 -0 lines 3",
            "diff -w bin.dat Modified +0 -0 Binary",
            "diff -w del.txt Deleted +0 -1 lines 1",
            "diff -w elsewhere/moved.txt Modified +0 -0 from moved.txt lines 0",
            "diff -w eof.txt Modified +1 -0 lines 3",
            "diff -w keep.txt Deleted +0 -1 lines 1",
            "diff -w models/loras/put_here Deleted +0 -1 lines 1",
            "diff -w new.txt Added +2 -0 lines 2",
            "diff -w new_name.txt Modified +0 -0 from old_name.txt lines 0",
            "diff -w newdir/one.txt Added +1 -0 lines 1",
            "diff -w newdir/two.txt Added +1 -0 lines 1",
            "diff -w sub/x.txt Modified +1 -1 lines 3",
            "diff -w ws.txt Modified +0 -0 lines 0",
        ],
    );
    assert_eq!(
        space(&repo.top.join("sub")),
        "summary main files 1 +1 -1 stashes 0 ahead 0 behind 0"
    );
    check(
        body(&repo.top, false, "ws.txt"),
        &[
            "Modified +2 -2",
            "Removed Some(1) None \"let a = 1;\"",
            "Removed Some(2) None \"let b = 2;\"",
            "Added None Some(1) \"let  a = 1;\"",
            "Added None Some(2) \"let b =\\t2;\"",
        ],
    );
    check(body(&repo.top, true, "ws.txt"), &["Modified +0 -0"]);
    check(
        body(&repo.top, false, "eof.txt"),
        &[
            "Modified +2 -1",
            "Same Some(1) Some(1) \"a\"",
            "Removed Some(2) None \"b\"",
            "Added None Some(2) \"b\"",
            "Added None Some(3) \"c\"",
        ],
    );
    check(
        body(&repo.top, false, "a.txt"),
        &[
            "Modified +2 -2",
            "Same Some(1) Some(1) \"1\"",
            "Removed Some(2) None \"2\"",
            "Added None Some(2) \"two\"",
            "Same Some(3) Some(3) \"3\"",
            "Removed Some(4) None \"4\"",
            "Same Some(5) Some(4) \"5\"",
            "Added None Some(5) \"six\"",
        ],
    );
}

#[test]
fn a_history_with_refs_merges_and_renames_is_read() {
    let repo = Repo::init("main");
    repo.commit(
        "one\nstill the subject\n\nbody",
        &[("a.txt", Some(&lines(20, "a")))],
    );
    let base = repo.head();
    repo.git(&["tag", "v1"]);
    repo.git(&["tag", "-a", "-m", "annotated", "v1a"]);
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://example.invalid/repo.git",
    ]);
    repo.git(&["update-ref", "refs/remotes/origin/main", &base]);
    repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    repo.git(&["branch", "-q", "--set-upstream-to=origin/main"]);
    repo.git(&["mv", "a.txt", "b.txt"]);
    repo.commit(
        "rename",
        &[("b.txt", Some(&format!("{}extra\n", lines(20, "a"))))],
    );
    repo.git(&["checkout", "-q", "-b", "side"]);
    repo.commit("side", &[("side.txt", Some("side\n"))]);
    repo.commit(" lead  spaces\t x\n \t\nbody", &[("lead.txt", Some("l\n"))]);
    let wrapped = repo.commit("wrapped\n  subject\tline\n\n", &[("wrap.txt", Some("w\n"))]);
    repo.git(&["checkout", "-q", "main"]);
    repo.commit("drop", &[("b.txt", None), ("c.txt", Some("c\n"))]);
    repo.git(&["merge", "-q", "--no-ff", "-m", "merge side", "side"]);
    repo.write("bin.dat", "\0\0\0");
    repo.git(&["add", "bin.dat"]);
    repo.git(&["commit", "-q", "-m", "binary"]);
    repo.write("c.txt", "c\nwip\n");
    repo.git(&["stash", "-q"]);
    check(
        state(&repo.top),
        &[
            "status (true, 0, 0, 0, 0, 0) lines ((0, 0), (0, 0))",
            "summary main files 0 +0 -0 stashes 1 ahead 7 behind 0",
            "diff more 0",
            "diff -w more 0",
        ],
    );
    check(
        history(&repo.top),
        &[
            "commit \"binary\" merge false unpushed true +0 -0 refs [\"main:Branch\"]",
            "  file more 0",
            "  file bin.dat Added +0 -0 Binary",
            "commit \"merge side\" merge true unpushed true +3 -0 refs []",
            "  file more 0",
            "  file lead.txt Added +1 -0 lines 1",
            "  file side.txt Added +1 -0 lines 1",
            "  file wrap.txt Added +1 -0 lines 1",
            "commit \"drop\" merge false unpushed true +1 -21 refs []",
            "  file more 0",
            "  file b.txt Deleted +0 -21 lines 21",
            "  file c.txt Added +1 -0 lines 1",
            "commit \"rename\" merge false unpushed true +21 -20 refs []",
            "  file more 0",
            "  file b.txt Modified +1 -0 from a.txt lines 21",
            "commit \"one still the subject\" merge false unpushed false +20 -0 refs [\"origin/main:Remote\", \"v1:Tag\", \"v1a:Tag\"]",
            "  file more 0",
            "  file a.txt Added +20 -0 lines 20",
        ],
    );
    let subjects = |id: &str| {
        let changes = diff::read(&repo.top, &Source::Commit(id.to_owned()), false);
        changes.expect("a diff").commit.expect("a commit").summary
    };
    assert_eq!(subjects(&wrapped), "wrapped subject\tline");
    let lead = repo.git(&["rev-parse", "side~1"]).trim().to_owned();
    assert_eq!(subjects(&lead), " lead  spaces\t x");
    repo.git(&["commit", "-q", "--amend", "-m", "binary again"]);
    check(
        history(&repo.top)[..3].to_vec(),
        &[
            "commit \"binary again\" merge false unpushed true +0 -0 refs [\"main:Branch\"]",
            "  file more 0",
            "  file bin.dat Added +0 -0 Binary",
        ],
    );
    repo.git(&["checkout", "-q", "--detach", "HEAD~1"]);
    check(
        state(&repo.top),
        &[
            "status (true, 0, 0, 0, 0, 0) lines ((0, 0), (0, 0))",
            "summary <detached> files 0 +0 -0 stashes 1 ahead 0 behind 0",
            "diff more 0",
            "diff -w more 0",
        ],
    );
    let unpushed = log::log(&repo.top, log::PAGE)
        .iter()
        .filter(|commit| commit.unpushed)
        .count();
    assert_eq!(unpushed, 0);
}

#[test]
fn a_conflict_is_read() {
    let repo = Repo::init("main");
    repo.commit("first", &[("a.txt", Some("1\n")), ("b.txt", Some("2\n"))]);
    repo.git(&["branch", "base"]);
    repo.git(&["branch", "other"]);
    repo.git(&["branch", "-q", "--set-upstream-to=base"]);
    repo.commit("two", &[("b.txt", Some("main\n"))]);
    repo.git(&["checkout", "-q", "other"]);
    repo.commit("other", &[("b.txt", Some("other\n"))]);
    repo.git(&["checkout", "-q", "main"]);
    assert!(!repo.merge("other"), "the merge conflicts");
    repo.write("new.txt", "n\n");
    repo.write("c.txt", "c\n");
    repo.git(&["add", "c.txt"]);
    repo.write("c.txt", "c2\n");
    check(
        state(&repo.top),
        &[
            "status (true, 3, 1, 1, 1, 1) lines ((1, 0), (2, 1))",
            "badge b.txt Conflicted",
            "badge c.txt Added",
            "badge new.txt Untracked",
            "staged c.txt Added",
            "unstaged b.txt Conflicted",
            "unstaged c.txt Modified",
            "unstaged new.txt Untracked",
            "summary main files 2 +1 -0 stashes 0 ahead 1 behind 0",
            "diff more 0",
            "diff b.txt Conflicted +0 -0 lines 0",
            "diff c.txt Added +1 -0 lines 1",
            "diff new.txt Added +1 -0 lines 1",
            "diff -w more 0",
            "diff -w b.txt Conflicted +0 -0 lines 0",
            "diff -w c.txt Added +1 -0 lines 1",
            "diff -w new.txt Added +1 -0 lines 1",
        ],
    );
    check(
        history(&repo.top),
        &[
            "commit \"two\" merge false unpushed true +1 -1 refs [\"main:Branch\"]",
            "  file more 0",
            "  file b.txt Modified +1 -1 lines 2",
            "commit \"first\" merge false unpushed false +2 -0 refs [\"base:Branch\"]",
            "  file more 0",
            "  file a.txt Added +1 -0 lines 1",
            "  file b.txt Added +1 -0 lines 1",
        ],
    );
}

#[test]
fn a_linked_worktree_is_read() {
    let repo = worktree_changes();
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "everything"]);
    let linked = repo.top.join("linked");
    repo.git(&["worktree", "add", "-q", "-b", "feature", "linked"]);
    fixture::write(&linked.join("a.txt"), "changed in the worktree\n");
    fixture::write(&linked.join("fresh.txt"), "fresh\n");
    assert_eq!(repo::toplevel(&linked), Some(linked.clone()));
    check(
        state(&linked),
        &[
            "status (true, 2, 0, 1, 1, 0) lines ((0, 0), (2, 5))",
            "badge a.txt Modified",
            "badge fresh.txt Untracked",
            "unstaged a.txt Modified",
            "unstaged fresh.txt Untracked",
            "summary feature files 1 +1 -5 stashes 0 ahead 0 behind 0",
            "diff more 0",
            "diff a.txt Modified +1 -5 lines 6",
            "diff fresh.txt Added +1 -0 lines 1",
            "diff -w more 0",
            "diff -w a.txt Modified +1 -5 lines 6",
            "diff -w fresh.txt Added +1 -0 lines 1",
        ],
    );
    let everything = [
        "commit \"everything\" merge false unpushed false +34 -29 refs [\"feature:Branch\", \"main:Branch\"]",
        "  file more 0",
        "  file a.txt Modified +2 -2 lines 7",
        "  file b.txt Modified +2 -0 lines 3",
        "  file bin.dat Modified +0 -0 Binary",
        "  file del.txt Deleted +0 -1 lines 1",
        "  file elsewhere/moved.txt Modified +0 -0 from moved.txt lines 0",
        "  file eof.txt Modified +2 -1 lines 4",
        "  file models/loras/put_here Deleted +0 -1 lines 1",
        "  file new.txt Added +2 -0 lines 2",
        "  file new_name.txt Modified +0 -0 from old_name.txt lines 0",
        "  file newdir/one.txt Added +1 -0 lines 1",
        "  file newdir/two.txt Added +1 -0 lines 1",
        "  file sub/x.txt Modified +1 -1 lines 3",
        "  file ws.txt Modified +2 -2 lines 4",
        "commit \"tracked inside ignored folders\" merge false unpushed false +5 -0 refs []",
        "  file more 0",
        "  file .gitignore Modified +2 -0 lines 4",
        "  file assets/deep/tracked.txt Added +1 -0 lines 1",
        "  file assets/keep.txt Added +1 -0 lines 1",
        "  file models/loras/put_here Added +1 -0 lines 1",
        "commit \"binary\" merge false unpushed false +0 -0 refs []",
        "  file more 0",
        "  file bin.dat Added +0 -0 Binary",
        "commit \"first\" merge false unpushed false +37 -0 refs []",
        "  file more 0",
        "  file .gitignore Added +2 -0 lines 2",
        "  file a.txt Added +5 -0 lines 5",
        "  file b.txt Added +1 -0 lines 1",
        "  file del.txt Added +1 -0 lines 1",
        "  file eof.txt Added +2 -0 lines 2",
        "  file keep.txt Added +1 -0 lines 1",
        "  file moved.txt Added +9 -0 lines 9",
        "  file old_name.txt Added +12 -0 lines 12",
        "  file sub/x.txt Added +2 -0 lines 2",
        "  file ws.txt Added +2 -0 lines 2",
    ];
    check(history(&linked), &everything);
    check(history(&repo.top), &everything);
    check(
        state(&repo.top),
        &[
            "status (true, 1, 0, 0, 1, 0) lines ((0, 0), (0, 0))",
            "badge linked Untracked",
            "unstaged linked Untracked",
            "ignored assets/cache",
            "ignored assets/empty",
            "ignored models",
            "ignored plain",
            "ignored target",
            "ignored x.log",
            "summary main files 0 +0 -0 stashes 0 ahead 0 behind 0",
            "diff more 0",
            "diff linked/ Added +0 -0 lines 0",
            "diff -w more 0",
            "diff -w linked/ Added +0 -0 lines 0",
        ],
    );
}

#[test]
fn an_unborn_branch_is_read() {
    let repo = Repo::init("trunk");
    repo.write("notes.md", "one\ntwo\n");
    repo.write("dir/inner.md", "inner\n");
    check(
        state(&repo.top),
        &[
            "status (true, 2, 0, 0, 2, 0) lines ((0, 0), (2, 0))",
            "badge dir Untracked",
            "badge notes.md Untracked",
            "unstaged dir Untracked",
            "unstaged notes.md Untracked",
            "summary trunk files 0 +0 -0 stashes 0 ahead 0 behind 0",
            "diff more 0",
            "diff dir/inner.md Added +1 -0 lines 1",
            "diff notes.md Added +2 -0 lines 2",
            "diff -w more 0",
            "diff -w dir/inner.md Added +1 -0 lines 1",
            "diff -w notes.md Added +2 -0 lines 2",
        ],
    );
    repo.git(&["add", "notes.md"]);
    check(
        state(&repo.top),
        &[
            "status (true, 2, 1, 0, 1, 0) lines ((2, 0), (0, 0))",
            "badge dir Untracked",
            "badge notes.md Added",
            "staged notes.md Added",
            "unstaged dir Untracked",
            "summary trunk files 1 +2 -0 stashes 0 ahead 0 behind 0",
            "diff more 0",
            "diff dir/inner.md Added +1 -0 lines 1",
            "diff notes.md Added +2 -0 lines 2",
            "diff -w more 0",
            "diff -w dir/inner.md Added +1 -0 lines 1",
            "diff -w notes.md Added +2 -0 lines 2",
        ],
    );
    assert!(history(&repo.top).is_empty());
}

#[test]
fn modes_links_and_awkward_text_are_read() {
    let repo = Repo::init("main");
    let repeated = "x\n}\n\nx\n}\n\nfn a() {\n}\n";
    repo.commit(
        "first",
        &[
            ("run.sh", Some("echo hi\n")),
            ("link.txt", Some("was a file\n")),
            ("rep.txt", Some(repeated)),
            ("crlf.txt", Some("a\r\nb\r\nc\r\n")),
            ("empty.txt", Some("")),
            ("blank.txt", Some("a\n\n\nb\n")),
            ("swap.txt", Some("one\ntwo\nthree\nfour\nfive\nsix\n")),
            ("tail.txt", Some("a\n.coverage\nREADME")),
        ],
    );
    repo.git(&["update-index", "--chmod=+x", "run.sh"]);
    std::fs::remove_file(repo.top.join("link.txt")).expect("link.txt removed");
    std::os::unix::fs::symlink("rep.txt", repo.top.join("link.txt")).expect("a symlink");
    std::os::unix::fs::symlink("nowhere", repo.top.join("dangling")).expect("a symlink");
    repo.write("rep.txt", "x\n}\n\nfn b() {\n}\n\nx\n}\n\nfn a() {\n}\n");
    repo.write("crlf.txt", "a\r\nB\r\nc\r\n");
    repo.write("empty.txt", "now\n");
    repo.write("blank.txt", "a\n \n\t\nb\n");
    repo.write("swap.txt", "four\nfive\nsix\none\ntwo\nthree\n");
    repo.write("tail.txt", "a\n.coverage");
    check(
        state(&repo.top),
        &[
            "status (true, 9, 1, 8, 1, 0) lines ((0, 0), (13, 9))",
            "badge blank.txt Modified",
            "badge crlf.txt Modified",
            "badge dangling Untracked",
            "badge empty.txt Modified",
            "badge link.txt Modified",
            "badge rep.txt Modified",
            "badge run.sh Modified",
            "badge swap.txt Modified",
            "badge tail.txt Modified",
            "staged run.sh Modified",
            "unstaged blank.txt Modified",
            "unstaged crlf.txt Modified",
            "unstaged dangling Untracked",
            "unstaged empty.txt Modified",
            "unstaged link.txt Modified",
            "unstaged rep.txt Modified",
            "unstaged run.sh Modified",
            "unstaged swap.txt Modified",
            "unstaged tail.txt Modified",
            "summary main files 9 +12 -9 stashes 0 ahead 0 behind 0",
            "diff more 0",
            "diff blank.txt Modified +2 -2 lines 6",
            "diff crlf.txt Modified +1 -1 lines 4",
            "diff dangling Added +1 -0 lines 1",
            "diff empty.txt Modified +1 -0 lines 1",
            "diff link.txt Deleted +0 -1 lines 1",
            "diff link.txt Added +1 -0 lines 1",
            "diff rep.txt Modified +3 -0 lines 11",
            "diff swap.txt Modified +3 -3 lines 9",
            "diff tail.txt Modified +1 -2 lines 4",
            "diff -w more 0",
            "diff -w blank.txt Modified +0 -0 lines 0",
            "diff -w crlf.txt Modified +1 -1 lines 4",
            "diff -w dangling Added +1 -0 lines 1",
            "diff -w empty.txt Modified +1 -0 lines 1",
            "diff -w link.txt Deleted +0 -1 lines 1",
            "diff -w link.txt Added +1 -0 lines 1",
            "diff -w rep.txt Modified +3 -0 lines 11",
            "diff -w swap.txt Modified +3 -3 lines 9",
            "diff -w tail.txt Modified +0 -1 lines 3",
        ],
    );
    check(
        body(&repo.top, false, "link.txt"),
        &[
            "Deleted +0 -1",
            "Removed Some(1) None \"was a file\"",
            "Added +1 -0",
            "Added None Some(1) \"rep.txt\"",
        ],
    );
    check(
        body(&repo.top, false, "rep.txt"),
        &[
            "Modified +3 -0",
            "Same Some(1) Some(1) \"x\"",
            "Same Some(2) Some(2) \"}\"",
            "Same Some(3) Some(3) \"\"",
            "Added None Some(4) \"fn b() {\"",
            "Added None Some(5) \"}\"",
            "Added None Some(6) \"\"",
            "Same Some(4) Some(7) \"x\"",
            "Same Some(5) Some(8) \"}\"",
            "Same Some(6) Some(9) \"\"",
            "Same Some(7) Some(10) \"fn a() {\"",
            "Same Some(8) Some(11) \"}\"",
        ],
    );
    check(
        body(&repo.top, false, "swap.txt"),
        &[
            "Modified +3 -3",
            "Removed Some(1) None \"one\"",
            "Removed Some(2) None \"two\"",
            "Removed Some(3) None \"three\"",
            "Same Some(4) Some(1) \"four\"",
            "Same Some(5) Some(2) \"five\"",
            "Same Some(6) Some(3) \"six\"",
            "Added None Some(4) \"one\"",
            "Added None Some(5) \"two\"",
            "Added None Some(6) \"three\"",
        ],
    );
    check(
        body(&repo.top, false, "tail.txt"),
        &[
            "Modified +1 -2",
            "Same Some(1) Some(1) \"a\"",
            "Removed Some(2) None \".coverage\"",
            "Removed Some(3) None \"README\"",
            "Added None Some(2) \".coverage\"",
        ],
    );
    check(
        body(&repo.top, false, "blank.txt"),
        &[
            "Modified +2 -2",
            "Same Some(1) Some(1) \"a\"",
            "Removed Some(2) None \"\"",
            "Removed Some(3) None \"\"",
            "Added None Some(2) \" \"",
            "Added None Some(3) \"\\t\"",
            "Same Some(4) Some(4) \"b\"",
        ],
    );
    check(
        body(&repo.top, true, "tail.txt"),
        &[
            "Modified +0 -1",
            "Same Some(1) Some(1) \"a\"",
            "Same Some(2) Some(2) \".coverage\"",
            "Removed Some(4) None \"README\"",
        ],
    );
    check(body(&repo.top, true, "blank.txt"), &["Modified +0 -0"]);
    repo.git(&["add", "-A"]);
    check(
        state(&repo.top),
        &[
            "status (true, 8, 8, 0, 0, 0) lines ((13, 9), (0, 0))",
            "badge blank.txt Modified",
            "badge crlf.txt Modified",
            "badge dangling Added",
            "badge empty.txt Modified",
            "badge link.txt Modified",
            "badge rep.txt Modified",
            "badge swap.txt Modified",
            "badge tail.txt Modified",
            "staged blank.txt Modified",
            "staged crlf.txt Modified",
            "staged dangling Added",
            "staged empty.txt Modified",
            "staged link.txt Modified",
            "staged rep.txt Modified",
            "staged swap.txt Modified",
            "staged tail.txt Modified",
            "summary main files 9 +13 -9 stashes 0 ahead 0 behind 0",
            "diff more 0",
            "diff blank.txt Modified +2 -2 lines 6",
            "diff crlf.txt Modified +1 -1 lines 4",
            "diff dangling Added +1 -0 lines 1",
            "diff empty.txt Modified +1 -0 lines 1",
            "diff link.txt Deleted +0 -1 lines 1",
            "diff link.txt Added +1 -0 lines 1",
            "diff rep.txt Modified +3 -0 lines 11",
            "diff swap.txt Modified +3 -3 lines 9",
            "diff tail.txt Modified +1 -2 lines 4",
            "diff -w more 0",
            "diff -w blank.txt Modified +0 -0 lines 0",
            "diff -w crlf.txt Modified +1 -1 lines 4",
            "diff -w dangling Added +1 -0 lines 1",
            "diff -w empty.txt Modified +1 -0 lines 1",
            "diff -w link.txt Deleted +0 -1 lines 1",
            "diff -w link.txt Added +1 -0 lines 1",
            "diff -w rep.txt Modified +3 -0 lines 11",
            "diff -w swap.txt Modified +3 -3 lines 9",
            "diff -w tail.txt Modified +0 -1 lines 3",
        ],
    );
    repo.git(&["commit", "-q", "-m", "second"]);
    check(
        state(&repo.top),
        &[
            "status (true, 0, 0, 0, 0, 0) lines ((0, 0), (0, 0))",
            "summary main files 0 +0 -0 stashes 0 ahead 0 behind 0",
            "diff more 0",
            "diff -w more 0",
        ],
    );
    check(
        history(&repo.top),
        &[
            "commit \"second\" merge false unpushed false +13 -9 refs [\"main:Branch\"]",
            "  file more 0",
            "  file blank.txt Modified +2 -2 lines 6",
            "  file crlf.txt Modified +1 -1 lines 4",
            "  file dangling Added +1 -0 lines 1",
            "  file empty.txt Modified +1 -0 lines 1",
            "  file link.txt Deleted +0 -1 lines 1",
            "  file link.txt Added +1 -0 lines 1",
            "  file rep.txt Modified +3 -0 lines 11",
            "  file swap.txt Modified +3 -3 lines 9",
            "  file tail.txt Modified +1 -2 lines 4",
            "commit \"first\" merge false unpushed false +26 -0 refs []",
            "  file more 0",
            "  file blank.txt Added +4 -0 lines 4",
            "  file crlf.txt Added +3 -0 lines 3",
            "  file empty.txt Added +0 -0 lines 0",
            "  file link.txt Added +1 -0 lines 1",
            "  file rep.txt Added +8 -0 lines 8",
            "  file run.sh Added +1 -0 lines 1",
            "  file swap.txt Added +6 -0 lines 6",
            "  file tail.txt Added +3 -0 lines 3",
        ],
    );
}

#[test]
fn past_the_file_limit_the_rest_are_counted() {
    const FILES: usize = 450;
    let repo = Repo::init("main");
    let files: Vec<(String, String)> = (0..FILES)
        .map(|at| (format!("f/{at:03}.txt"), format!("{at}\n")))
        .collect();
    let commit: Vec<(&str, Option<&str>)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), Some(text.as_str())))
        .collect();
    let id = repo.commit("many", &commit);
    for (path, _) in &files {
        repo.write(path, "changed\n");
    }
    let more = FILES - diff::MAX_FILES;
    let changes = diff::read(&repo.top, &Source::Uncommitted, false).expect("a diff");
    assert_eq!((changes.files.len(), changes.more), (diff::MAX_FILES, more));
    assert_eq!(changes.files[0].name, "f/000.txt");
    let view = status::status(&repo.top, true).view();
    assert_eq!(view.0, (true, FILES, 0, FILES, 0, 0));
    assert_eq!(view.1, ((0, 0), (FILES, FILES)));
    let changes = diff::read(&repo.top, &Source::Commit(id), false).expect("a diff");
    assert_eq!((changes.files.len(), changes.more), (diff::MAX_FILES, more));
}

#[test]
fn a_large_file_shows_its_counts_without_lines() {
    let repo = Repo::init("main");
    repo.commit("big", &[("big.txt", Some(&lines(25_000, "big")))]);
    repo.write("big.txt", &lines(25_001, "big"));
    repo.write("near.txt", &lines(19_999, "near"));
    check(
        state(&repo.top),
        &[
            "status (true, 2, 0, 1, 1, 0) lines ((0, 0), (20000, 0))",
            "badge big.txt Modified",
            "badge near.txt Untracked",
            "unstaged big.txt Modified",
            "unstaged near.txt Untracked",
            "summary main files 1 +1 -0 stashes 0 ahead 0 behind 0",
            "diff more 0",
            "diff big.txt Modified +1 -0 TooLarge",
            "diff near.txt Added +19999 -0 lines 19999",
            "diff -w more 0",
            "diff -w big.txt Modified +1 -0 TooLarge",
            "diff -w near.txt Added +19999 -0 lines 19999",
        ],
    );
    check(
        history(&repo.top),
        &[
            "commit \"big\" merge false unpushed false +25000 -0 refs [\"main:Branch\"]",
            "  file more 0",
            "  file big.txt Added +25000 -0 TooLarge",
        ],
    );
}

fn git_lines(patch: &str, path: &str) -> Vec<String> {
    let header = format!("diff --git a/{path} b/{path}\n");
    let Some(start) = patch.find(&header) else {
        return Vec::new();
    };
    let rest = &patch[start + header.len()..];
    let end = rest.find("\ndiff --git ").map_or(rest.len(), |at| at + 1);
    rest[..end]
        .lines()
        .skip_while(|line| !line.starts_with("@@"))
        .skip(1)
        .filter(|line| !line.starts_with('\\'))
        .map(|line| line.trim_end_matches('\r').to_owned())
        .collect()
}

#[track_caller]
fn against_git(dir: &Path, source: &Source, range: &[&str]) -> usize {
    let run = |extra: &str| {
        let mut args = vec![
            "diff",
            extra,
            "--no-renames",
            "--no-color",
            "--no-ext-diff",
            "--diff-algorithm=myers",
            "--no-indent-heuristic",
            "--src-prefix=a/",
            "--dst-prefix=b/",
        ];
        args.extend_from_slice(range);
        fixture::git(dir, &args)
    };
    let (numstat, patch) = (run("--numstat"), run("-U99999999"));
    let changes = diff::read(dir, source, false).expect("a diff");
    let mut compared = 0;
    for line in numstat.lines() {
        let fields: Vec<&str> = line.splitn(3, '\t').collect();
        let path = fields[2];
        let file = changes
            .files
            .iter()
            .find(|file| file.name == path)
            .unwrap_or_else(|| panic!("{path} is read"));
        let shown = git_lines(&patch, path);
        let marked = |mark: char| shown.iter().filter(|line| line.starts_with(mark)).count();
        let counts = match (fields[0].parse(), fields[1].parse()) {
            (Ok(0), Ok(0)) => (marked('+'), marked('-')),
            (added, removed) => (added.unwrap_or(0), removed.unwrap_or(0)),
        };
        assert_eq!((file.added, file.removed), counts, "{path} counts");
        assert_eq!(file.body == Body::Binary, fields[0] == "-", "{path} binary");
        if let Body::Lines(lines) = &file.body {
            let ours: Vec<String> = lines
                .iter()
                .map(|line| {
                    let mark = match line.kind {
                        diff::Kind::Same => ' ',
                        diff::Kind::Added => '+',
                        diff::Kind::Removed => '-',
                    };
                    format!("{mark}{}", line.text)
                })
                .collect();
            assert_eq!(ours, shown, "{path} lines");
        }
        compared += 1;
    }
    compared
}

fn commit_all(repo: &Repo, message: &str) -> (String, String) {
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", message]);
    let id = repo.head();
    (format!("{id}^"), id)
}

#[test]
fn line_endings_ident_and_diff_attributes_match_git() {
    let repo = Repo::init("main");
    repo.commit(
        "first",
        &[
            (
                ".gitattributes",
                Some("*.txt text\n*.bin -diff\n*.id ident\n*.dat diff\nraw.bin binary\n"),
            ),
            ("a.txt", Some("one\ntwo\n")),
            ("c.bin", Some("x\ny\n")),
            ("d.id", Some("$Id$\nbody\n")),
            ("e.dat", Some("a\0b\n")),
            ("raw.bin", Some("r\n")),
            ("plain.md", Some("p\r\nq\r\n")),
        ],
    );
    repo.write("a.txt", "one\r\ntwo\r\nthree\r\n");
    repo.write("c.bin", "x\nz\n");
    repo.write("d.id", "$Id: 0123456789abcdef $\nbody\nmore\n");
    repo.write("e.dat", "a\0b\nc\n");
    repo.write("raw.bin", "s\n");
    repo.write("plain.md", "p\r\nq\r\nr\r\n");
    assert_eq!(against_git(&repo.top, &Source::Uncommitted, &["HEAD"]), 6);
    assert_eq!(status::status(&repo.top, true).unstaged_lines, (4, 0));
    let (parent, id) = commit_all(&repo, "second");
    assert_eq!(
        against_git(&repo.top, &Source::Commit(id.clone()), &[&parent, &id]),
        6
    );
    let newest = &log::log(&repo.top, log::PAGE)[0];
    assert_eq!((newest.added, newest.removed), (4, 0));
}

#[test]
fn a_heavily_edited_file_diffs_back_to_both_sides() {
    let mut seed = 7u64;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize
    };
    let mut old = String::new();
    let mut new = String::new();
    for at in 0..6000 {
        let line = match next() % 5 {
            0 => "}\n".to_owned(),
            1 => format!("    call({});\n", next() % 40),
            _ => format!("line {at}\n"),
        };
        old.push_str(&line);
        match next() % 10 {
            0..=1 => new.push_str(&format!("changed {at}\n")),
            2 => {}
            3 => {
                new.push_str(&line);
                new.push_str(&format!("    extra({});\n", next() % 30));
            }
            _ => new.push_str(&line),
        }
    }
    let repo = Repo::init("main");
    repo.commit("first", &[("big.c", Some(&old))]);
    repo.write("big.c", &new);
    let changes = diff::read(&repo.top, &Source::Uncommitted, false).expect("a diff");
    let file = &changes.files[0];
    let Body::Lines(lines) = &file.body else {
        panic!("big.c has lines");
    };
    let side = |keep: diff::Kind| -> String {
        lines
            .iter()
            .filter(|line| line.kind == diff::Kind::Same || line.kind == keep)
            .map(|line| format!("{}\n", line.text))
            .collect()
    };
    assert_eq!(side(diff::Kind::Removed), old);
    assert_eq!(side(diff::Kind::Added), new);
    let count = |kind: diff::Kind| lines.iter().filter(|line| line.kind == kind).count();
    assert_eq!(
        (file.added, file.removed),
        (count(diff::Kind::Added), count(diff::Kind::Removed))
    );
    assert!(file.added >= 1200 && file.removed >= 1200);
}

#[test]
fn staged_only_changes_read_the_index_side() {
    let repo = Repo::init("main");
    repo.commit(
        "first",
        &[
            ("a.txt", Some("1\n2\n")),
            ("b.txt", Some("b\n")),
            ("c.txt", Some("c\n")),
            ("s.txt", Some("s\n")),
        ],
    );
    let stage = |path: &str, text: &str| {
        repo.write(path, text);
        repo.git(&["add", path]);
    };
    stage("a.txt", "1\n2\n3\n");
    repo.write("a.txt", "1\n2\n");
    stage("b.txt", "b\nstaged\n");
    repo.write("b.txt", "other\n");
    stage("c.txt", "c\nstaged\n");
    stage("s.txt", "s\nstaged\n");
    repo.git(&["update-index", "--skip-worktree", "s.txt"]);
    repo.write("s.txt", "only on disk\n");
    assert_eq!(against_git(&repo.top, &Source::Uncommitted, &["HEAD"]), 3);
    let changes = diff::read(&repo.top, &Source::Uncommitted, false).expect("a diff");
    let names: Vec<&str> = changes
        .files
        .iter()
        .map(|file| file.name.as_str())
        .collect();
    assert_eq!(names, ["b.txt", "c.txt", "s.txt"]);
}

#[test]
fn autocrlf_converts_like_git() {
    let repo = Repo::init("main");
    repo.commit(
        "first",
        &[("lf.txt", Some("a\nb\n")), ("kept.txt", Some("k\r\nl\r\n"))],
    );
    repo.git(&["config", "core.autocrlf", "true"]);
    repo.write("lf.txt", "a\r\nb\r\nc\r\n");
    repo.write("kept.txt", "k\r\nl\r\nm\r\n");
    assert_eq!(against_git(&repo.top, &Source::Uncommitted, &["HEAD"]), 2);
    assert_eq!(status::status(&repo.top, true).unstaged_lines, (2, 0));
}

#[test]
fn a_submodule_shows_its_moved_and_dirty_commit_like_git() {
    let sub = Repo::init("main");
    sub.commit("sub", &[("s.txt", Some("s\n"))]);
    let repo = Repo::init("main");
    repo.commit("first", &[("a.txt", Some("a\n"))]);
    let source = sub.top.to_str().expect("a utf-8 path");
    repo.git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        source,
        "sub",
    ]);
    repo.git(&["commit", "-q", "-m", "add sub"]);
    let inner = repo.top.join("sub");
    let badge = || status::status(&repo.top, false).badge(&inner, false);
    assert_eq!(badge(), None);
    assert_eq!(against_git(&repo.top, &Source::Uncommitted, &["HEAD"]), 0);
    fixture::write(&inner.join("s.txt"), "t\n");
    assert_eq!(badge(), Some(status::Badge::Modified));
    assert_eq!(against_git(&repo.top, &Source::Uncommitted, &["HEAD"]), 1);
    fixture::write(&inner.join("s.txt"), "s\n");
    fixture::write(&inner.join("new.txt"), "n\n");
    assert_eq!(badge(), Some(status::Badge::Modified));
    assert_eq!(against_git(&repo.top, &Source::Uncommitted, &["HEAD"]), 0);
    let listed = diff::read(&repo.top, &Source::Uncommitted, false).expect("a diff");
    assert!(listed.files.iter().all(|file| file.name != "sub"));
    fixture::write(&inner.join("s.txt"), "t\n");
    fixture::git(&inner, &["commit", "-q", "-a", "-m", "moved"]);
    assert_eq!(badge(), Some(status::Badge::Modified));
    assert_eq!(against_git(&repo.top, &Source::Uncommitted, &["HEAD"]), 1);
    fixture::write(&inner.join("s.txt"), "u\n");
    assert_eq!(against_git(&repo.top, &Source::Uncommitted, &["HEAD"]), 1);
    assert_eq!(status::status(&repo.top, true).unstaged_lines, (1, 1));
    let (parent, id) = commit_all(&repo, "bump");
    assert_eq!(
        against_git(&repo.top, &Source::Commit(id.clone()), &[&parent, &id]),
        1
    );
    let newest = &log::log(&repo.top, log::PAGE)[0];
    assert_eq!((newest.added, newest.removed), (1, 1));
}
