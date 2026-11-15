use std::{
    path::{Path, PathBuf},
    process::Command,
};

pub struct Repo {
    _dir: tempfile::TempDir,
    pub top: PathBuf,
}

impl Repo {
    pub fn init(head: &str) -> Repo {
        let dir = tempfile::tempdir().expect("a temp dir");
        let top = dir.path().canonicalize().expect("a canonical temp dir");
        let repo = Repo { _dir: dir, top };
        repo.git(&["init", "-q", "-b", head]);
        repo
    }

    pub fn git(&self, args: &[&str]) -> String {
        git(&self.top, args)
    }

    pub fn write(&self, path: &str, text: &str) {
        write(&self.top.join(path), text);
    }

    pub fn commit(&self, message: &str, files: &[(&str, Option<&str>)]) -> String {
        for (path, text) in files {
            match text {
                Some(text) => {
                    self.write(path, text);
                    self.git(&["add", "--", path]);
                }
                None => {
                    self.git(&["rm", "-q", "--", path]);
                }
            }
        }
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        self.head()
    }

    pub fn merge(&self, branch: &str) -> bool {
        command(&self.top)
            .args(["merge", "-q", "--no-edit", branch])
            .output()
            .expect("git runs")
            .status
            .success()
    }

    pub fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"]).trim().to_owned()
    }
}

pub fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("a parent folder");
    }
    std::fs::write(path, text).expect("a written file");
}

fn command(dir: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Ada")
        .env("GIT_AUTHOR_EMAIL", "ada@example.com")
        .env("GIT_COMMITTER_NAME", "Ada")
        .env("GIT_COMMITTER_EMAIL", "ada@example.com");
    command
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = command(dir).args(args).output().expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}
