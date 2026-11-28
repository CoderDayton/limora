use crate::{Error, cli, worktree::check_branch};
use std::path::Path;

const FORMAT: &str =
    "--format=%(HEAD)%00%(refname:short)%00%(upstream:short)%00%(committerdate:unix)%00%(subject)";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub upstream: Option<String>,
    pub subject: String,
    pub time: i64,
    pub current: bool,
}

pub fn local(dir: &Path) -> Result<Vec<Branch>, Error> {
    let out = cli::run(
        dir,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            FORMAT,
            "refs/heads",
        ],
    )?;
    Ok(out.lines().filter_map(parse).collect())
}

fn parse(line: &str) -> Option<Branch> {
    let mut fields = line.split('\0');
    let current = fields.next()? == "*";
    let name = fields.next()?.to_owned();
    let upstream = Some(fields.next()?.to_owned()).filter(|upstream| !upstream.is_empty());
    let time = fields.next()?.parse().unwrap_or_default();
    let subject = fields.next().unwrap_or_default().to_owned();
    Some(Branch {
        name,
        upstream,
        subject,
        time,
        current,
    })
}

pub fn switch(dir: &Path, branch: &str) -> Result<(), Error> {
    check_branch(branch).map_err(Error::new)?;
    cli::run(dir, &["switch", "--no-guess", branch]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Repo;

    #[test]
    fn branches_list_newest_first_with_the_current_one_marked() {
        let repo = Repo::init("main");
        let made = std::process::Command::new("git")
            .current_dir(&repo.top)
            .args(["commit", "-q", "--allow-empty", "-m", "first"])
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Ada")
            .env("GIT_AUTHOR_EMAIL", "ada@example.com")
            .env("GIT_COMMITTER_NAME", "Ada")
            .env("GIT_COMMITTER_EMAIL", "ada@example.com")
            .env("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
            .status()
            .expect("git runs");
        assert!(made.success());
        repo.git(&["branch", "old"]);
        repo.git(&["switch", "-q", "-c", "new"]);
        repo.commit("second", &[("a.txt", Some("a"))]);
        let branches = local(&repo.top).expect("branches");
        let names: Vec<&str> = branches.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names[0], "new");
        assert_eq!(names.len(), 3);
        assert!(branches[0].current);
        assert_eq!(branches[0].subject, "second");
        assert!(branches.iter().filter(|b| b.current).count() == 1);
        assert!(branches.iter().all(|b| b.upstream.is_none() && b.time > 0));
    }

    #[test]
    fn a_switch_carries_changes_or_refuses_when_they_would_be_lost() {
        let repo = Repo::init("main");
        repo.commit("base", &[("a.txt", Some("one"))]);
        repo.git(&["switch", "-q", "-c", "other"]);
        repo.commit("change", &[("a.txt", Some("two"))]);
        repo.write("b.txt", "untracked");
        switch(&repo.top, "main").expect("a clean switch");
        assert_eq!(repo.git(&["branch", "--show-current"]).trim(), "main");
        repo.write("a.txt", "edited");
        let refused = switch(&repo.top, "other").expect_err("would overwrite a.txt");
        assert!(refused.to_string().contains("a.txt"), "{refused}");
        assert_eq!(repo.git(&["branch", "--show-current"]).trim(), "main");
        assert!(switch(&repo.top, "--orphan").is_err());
    }
}
