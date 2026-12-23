//! Cloning a repository from its address: the newest commit first, so its
//! files can be used at once, then the rest of its history.
mod address;
mod progress;
mod run;

pub use address::{Address, Refusal, parse, shown};
pub use progress::{Progress, Stage};
pub use run::{Cancel, Failure};

use crate::cli;
use run::{Fault, Run};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

/// Set in a clone's config until its history is whole.
const MARK: &str = "limora.history";
const MARKED: &str = "limora.history=pending";
/// Where the history arrives, inside `.git`.
const STORE: &str = "limora-history";
const CHECK_LIMIT: Duration = Duration::from_secs(20);
/// Folder names tried before giving up on a free one.
const NAMES: u32 = 100;

/// What the server says about an address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The address that answered.
    pub url: String,
    /// The branch, or tag, a clone starts on; `None` in an empty repository.
    pub branch: Option<String>,
    /// The pull request asked for, when the server has it.
    pub pull: Option<u64>,
    /// What was asked for and is not there: "Branch dev", "Pull request #4".
    pub missing: Option<String>,
}

/// Ask the server about `address`, over its other protocol too if the first
/// one is turned down.
pub fn check(address: &Address, cancel: &Cancel) -> Result<Found, Failure> {
    match ask(address, &address.url, cancel) {
        Err(Failure::Failed(first)) => match &address.twin {
            Some(twin) => ask(address, twin, cancel).map_err(|second| match second {
                Failure::Cancelled => second,
                Failure::Failed(_) => Failure::Failed(first),
            }),
            None => Err(Failure::Failed(first)),
        },
        answer => answer,
    }
}

fn ask(address: &Address, url: &str, cancel: &Cancel) -> Result<Found, Failure> {
    let mut args = vec!["ls-remote".to_owned(), "--symref".into(), "--".into()];
    args.extend([url.to_owned(), "HEAD".into()]);
    if let Some(reference) = &address.reference {
        let first = reference.split('/').next().unwrap_or_default();
        // Such a name is no branch's, and would match others.
        if !first.contains(['*', '?', '[', '\\']) {
            args.push(format!("refs/heads/{first}*"));
            args.push(format!("refs/tags/{first}*"));
        }
    }
    if let Some(number) = address.pull {
        args.push(format!("refs/pull/{number}/head"));
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let run = Run {
        dir: &std::env::temp_dir(),
        url,
        cancel,
        limit: Some(CHECK_LIMIT),
    };
    let listed = run.git(&args, &mut |_| {}).map_err(|fault| fault.failure)?;
    Ok(answer(address, url, &listed))
}

fn answer(address: &Address, url: &str, listed: &str) -> Found {
    let mut head = None;
    let mut names = Vec::new();
    for (left, name) in listed.lines().filter_map(|line| line.split_once('\t')) {
        match left.strip_prefix("ref: refs/heads/") {
            Some(branch) if name == "HEAD" => head = Some(branch.to_owned()),
            Some(_) => {}
            None => names.push(name),
        }
    }
    let pull = address
        .pull
        .filter(|number| names.contains(&format!("refs/pull/{number}/head").as_str()));
    // A link runs on into a file's path: the longest name it starts with.
    let named = address.reference.as_deref().and_then(|reference| {
        names
            .iter()
            .filter_map(|name| {
                name.strip_prefix("refs/heads/")
                    .or_else(|| name.strip_prefix("refs/tags/"))
            })
            .filter(|name| {
                reference
                    .strip_prefix(name)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
            .max_by_key(|name| name.len())
            .map(str::to_owned)
    });
    let missing = match (&address.reference, address.pull) {
        (Some(reference), _) if named.is_none() => Some(format!("Branch {reference}")),
        (_, Some(number)) if pull.is_none() => Some(format!("Pull request #{number}")),
        _ => None,
    };
    Found {
        url: url.to_owned(),
        branch: named.or(head),
        pull,
        missing,
    }
}

/// Where a clone can go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Landing {
    Free(PathBuf),
    /// The name was taken, so another one is used.
    Beside(PathBuf),
    /// This repository is there already.
    Here(PathBuf),
}

/// Find a folder for `address` in `parent`; `None` when every name is taken.
/// `held` folders are promised to other clones.
pub fn landing(parent: &Path, address: &Address, held: &[PathBuf]) -> Option<Landing> {
    let free = |folder: &Path| {
        !held.iter().any(|held| held == folder)
            && match fs::read_dir(folder) {
                Ok(mut inside) => inside.next().is_none(),
                Err(_) => fs::symlink_metadata(folder).is_err(),
            }
    };
    let first = parent.join(&address.name);
    if free(&first) {
        return Some(Landing::Free(first));
    }
    if first.join(".git").exists() && !held.contains(&first) && is_clone(&first, address) {
        return Some(Landing::Here(first));
    }
    (2..NAMES)
        .map(|number| parent.join(format!("{}-{number}", address.name)))
        .find(|folder| free(folder))
        .map(Landing::Beside)
}

fn is_clone(folder: &Path, address: &Address) -> bool {
    let origin = cli::run(folder, &["config", "--get", "remote.origin.url"]);
    origin.is_ok_and(|origin| {
        let origin = address::identity(origin.trim());
        origin.is_some() && origin == address::identity(&address.url)
    })
}

/// Clone `found` into `folder`: the newest commit and its files. The rest
/// follows with [`fill`]. Returns what did not work of a pull request.
pub fn start(
    found: &Found,
    folder: &Path,
    cancel: &Cancel,
    on: &mut dyn FnMut(Progress),
) -> Result<Option<String>, Failure> {
    let parent = folder.parent().unwrap_or(folder);
    fs::create_dir_all(parent).map_err(|error| {
        Failure::Failed(format!("{} cannot be made: {error}", parent.display()))
    })?;
    let run = Run {
        dir: parent,
        url: &found.url,
        cancel,
        limit: None,
    };
    let into = folder.to_string_lossy();
    let branch = found
        .branch
        .as_ref()
        .map(|branch| format!("--branch={branch}"));
    let mut clone = |shallow: bool| {
        let mut args = vec!["clone", "--progress", "--origin=origin", "-c", MARKED];
        if shallow {
            args.push("--depth=1");
        }
        args.extend(branch.as_deref());
        args.extend(["--", &found.url, &into]);
        run.git(&args, on)
    };
    let shallow = match clone(true) {
        Ok(_) => true,
        // Some servers only give everything.
        Err(Fault {
            failure: Failure::Failed(_),
            stderr,
        }) if stderr.contains("shallow") => {
            clone(false).map_err(|fault| fault.failure)?;
            false
        }
        Err(fault) => return Err(fault.failure),
    };
    let Some(number) = found.pull else {
        return Ok(None);
    };
    match pull(number, shallow, &Run { dir: folder, ..run }, on) {
        Ok(()) => Ok(None),
        Err(Failure::Cancelled) => Ok(Some(format!("Pull request #{number} was not fetched"))),
        Err(Failure::Failed(error)) => Ok(Some(format!(
            "Pull request #{number} was not checked out: {error}"
        ))),
    }
}

/// Check out a pull request on a branch that pulls from it.
fn pull(
    number: u64,
    shallow: bool,
    run: &Run,
    on: &mut dyn FnMut(Progress),
) -> Result<(), Failure> {
    let head = format!("refs/pull/{number}/head");
    let branch = format!("pr-{number}");
    let refspec = format!("{head}:refs/heads/{branch}");
    let mut args = vec!["fetch", "--progress"];
    if shallow {
        args.push("--depth=1");
    }
    args.extend(["origin", &refspec]);
    run.git(&args, on).map_err(|fault| fault.failure)?;
    let tell = |args: &[&str]| {
        cli::run(run.dir, args)
            .map(drop)
            .map_err(|error| Failure::Failed(error.to_string()))
    };
    tell(&["config", &format!("branch.{branch}.remote"), "origin"])?;
    tell(&["config", &format!("branch.{branch}.merge"), &head])?;
    tell(&["checkout", "-q", &branch])
}

/// Whether limora cloned `folder` and its history is still to come.
pub fn unfilled(folder: &Path) -> bool {
    folder.join(".git").exists() && cli::run(folder, &["config", "--local", "--get", MARK]).is_ok()
}

/// Fetch the rest of a clone's history, every branch and tag, which leaves
/// it as a plain `git clone` would.
pub fn fill(folder: &Path, cancel: &Cancel, on: &mut dyn FnMut(Progress)) -> Result<(), Failure> {
    let read = |args: &[&str]| {
        cli::run(folder, args)
            .map(|text| text.trim().to_owned())
            .map_err(|error| Failure::Failed(error.to_string()))
    };
    let url = read(&["config", "--get", "remote.origin.url"])?;
    let every = "+refs/heads/*:refs/remotes/origin/*";
    read(&["config", "--replace-all", "remote.origin.fetch", every])?;
    let run = Run {
        dir: folder,
        url: &url,
        cancel,
        limit: None,
    };
    let shallow = || read(&["rev-parse", "--is-shallow-repository"]).map(|is| is == "true");
    let adopted = shallow()? && {
        let git_dir = PathBuf::from(read(&["rev-parse", "--absolute-git-dir"])?);
        let store = git_dir.join(STORE);
        let adopted = adopt(&git_dir, &store, &run, on);
        let _ = fs::remove_dir_all(&store);
        if cancel.is_cancelled() {
            return Err(Failure::Cancelled);
        }
        adopted.is_some()
    };
    let mut args = vec!["fetch", "--progress", "--tags"];
    if shallow()? {
        args.push("--unshallow");
    }
    args.push("origin");
    // After an adoption only the names are left to fetch.
    let on: &mut dyn FnMut(Progress) = if adopted { &mut |_| {} } else { on };
    run.git(&args, on).map_err(|fault| fault.failure)?;
    read(&["config", "--local", "--unset-all", MARK]).map(drop)
}

/// Fetch everything into an empty `store` and move its packs into the clone.
/// A server sends an empty repository the packs it has ready; for
/// `--unshallow` it computes one, which takes GitHub several times as long.
/// `None` when that did not work and the clone is as it was.
fn adopt(git_dir: &Path, store: &Path, run: &Run, on: &mut dyn FnMut(Progress)) -> Option<()> {
    let _ = fs::remove_dir_all(store);
    let format = cli::run(run.dir, &["rev-parse", "--show-object-format"]).ok()?;
    let format = format!("--object-format={}", format.trim());
    let into = store.to_str()?;
    cli::run(run.dir, &["init", "-q", "--bare", &format, into]).ok()?;
    let pulls = cli::run(run.dir, &["config", "--get-regexp", r"^branch\..*\.merge$"]);
    let pulls: Vec<String> = pulls
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.rsplit_once(' '))
        .filter(|(_, name)| name.starts_with("refs/pull/"))
        .map(|(_, name)| format!("+{name}:{name}"))
        .collect();
    let mut args = vec![
        "--git-dir=.",
        "-c",
        // Keep even a small fetch as a pack.
        "fetch.unpackLimit=1",
        "-c",
        "maintenance.auto=false",
        "-c",
        "gc.auto=0",
        "fetch",
        "--progress",
        "--",
        run.url,
        "+refs/heads/*:refs/heads/*",
        "+refs/tags/*:refs/tags/*",
    ];
    args.extend(pulls.iter().map(String::as_str));
    Run { dir: store, ..*run }.git(&args, on).ok()?;
    // With each cut-off commit in the store, so is all that came before it.
    // One that was force-pushed away meanwhile is not.
    let cuts = fs::read_to_string(git_dir.join("shallow")).ok()?;
    for cut in cuts.lines() {
        cli::run(store, &["--git-dir=.", "cat-file", "-e", cut]).ok()?;
    }
    let mut packs: Vec<PathBuf> = fs::read_dir(store.join("objects/pack"))
        .ok()?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .collect();
    // git takes a pack for whole once its index is there.
    packs.sort_by_key(|path| path.extension().is_some_and(|kind| kind == "idx"));
    let home = git_dir.join("objects/pack");
    for pack in packs {
        fs::rename(&pack, home.join(pack.file_name()?)).ok()?;
    }
    fs::remove_file(git_dir.join("shallow")).ok()
}

#[cfg(test)]
mod tests;
