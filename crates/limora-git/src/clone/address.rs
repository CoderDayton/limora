//! Reading a repository's address out of whatever was pasted.

/// Hosts whose repositories have the same path over HTTPS and SSH.
const TWINS: [&str; 4] = ["github.com", "gitlab.com", "bitbucket.org", "codeberg.org"];
const SCHEMES: [&str; 5] = ["https", "http", "ssh", "git", "file"];
/// `git clone` options whose value is the next word.
const VALUED: [&str; 14] = [
    "-o",
    "--origin",
    "-u",
    "--upload-pack",
    "-c",
    "--config",
    "-j",
    "--jobs",
    "--depth",
    "--filter",
    "--reference",
    "--template",
    "--separate-git-dir",
    "--shallow-since",
];

/// What to clone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    /// What git is given.
    pub url: String,
    /// The same repository over the other protocol, tried when `url` fails.
    pub twin: Option<String>,
    /// The folder a clone makes.
    pub name: String,
    /// The branch or tag asked for. From a web page's link it runs on into
    /// the path of a file, as nothing marks where the branch's name ends.
    pub reference: Option<String>,
    /// The GitHub pull request a link names.
    pub pull: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Not an address yet.
    Partial,
    Wrong(String),
}

fn wrong<T>(text: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal::Wrong(text.into()))
}

/// An address split up; `path` has no slash at either end.
struct Parts<'a> {
    scheme: &'a str,
    /// The user, and a password if there is one.
    user: Option<&'a str>,
    /// With its port.
    host: &'a str,
    path: &'a str,
}

fn parts(url: &str) -> Option<Parts<'_>> {
    if let Some((scheme, rest)) = url.split_once("://") {
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (user, host) = match host.rsplit_once('@') {
            Some((user, host)) => (Some(user), host),
            None => (None, host),
        };
        return Some(Parts {
            scheme,
            user,
            host,
            path: path.trim_matches('/'),
        });
    }
    // `user@host:path`, SSH's short form: the colon comes before any slash.
    let (host, path) = url.split_once(':')?;
    let (user, host) = match host.rsplit_once('@') {
        Some((user, host)) => (Some(user), host),
        None => (None, host),
    };
    (!host.is_empty() && !host.contains('/')).then(|| Parts {
        scheme: "ssh",
        user,
        host,
        path: path.trim_matches('/'),
    })
}

/// `url` as it may be shown: without a password.
pub fn shown(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let end = rest.find('/').unwrap_or(rest.len());
    match rest[..end].rsplit_once('@') {
        Some((user, host)) => {
            let user = match user.split_once(':') {
                Some((user, _)) => format!("{user}@"),
                // A lone user over HTTPS is as often a token.
                None if scheme.starts_with("http") => String::new(),
                None => format!("{user}@"),
            };
            format!("{scheme}://{user}{host}{}", &rest[end..])
        }
        None => url.to_owned(),
    }
}

/// What tells two addresses of one repository to be the same.
pub(super) fn identity(url: &str) -> Option<(String, String)> {
    let parts = parts(url)?;
    let host = parts.host.split(':').next().unwrap_or_default();
    let path = parts.path.strip_suffix(".git").unwrap_or(parts.path);
    let host = host.trim_start_matches("www.").to_ascii_lowercase();
    // Only these are known not to tell case apart.
    let path = if TWINS.contains(&host.as_str()) {
        path.to_ascii_lowercase()
    } else {
        path.to_owned()
    };
    Some((host, path))
}

/// The address, folder and branch in a pasted `git clone …`; else the text.
fn command(text: &str) -> (&str, Option<&str>, Option<&str>) {
    let bare = text.strip_prefix("$ ").unwrap_or(text).trim_start();
    let Some(rest) = ["git clone ", "gh repo clone "]
        .iter()
        .find_map(|start| bare.strip_prefix(start))
    else {
        return (text, None, None);
    };
    let (mut address, mut folder, mut branch) = (None, None, None);
    let mut words = rest.split_whitespace();
    while let Some(word) = words.next() {
        match word {
            // What follows is another command.
            "&&" | ";" | "|" | "||" => break,
            "-b" | "--branch" => branch = words.next(),
            "--" => {}
            word if VALUED.contains(&word) => {
                words.next();
            }
            word if word.starts_with("--branch=") => branch = word.strip_prefix("--branch="),
            word if word.starts_with('-') => {}
            word if address.is_none() => address = Some(word),
            word if folder.is_none() => folder = Some(word),
            _ => {}
        }
    }
    (address.unwrap_or_default(), folder, branch)
}

fn plain(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// `text` with its %23s and the like turned back.
fn decoded(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let code = after
            .get(..2)
            .filter(|code| byte == b'%' && code.iter().all(u8::is_ascii_hexdigit))
            .and_then(|code| std::str::from_utf8(code).ok())
            .and_then(|code| u8::from_str_radix(code, 16).ok());
        bytes.push(code.unwrap_or(byte));
        rest = if code.is_some() { &after[2..] } else { after };
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// What a page's path says besides the repository.
#[derive(Default)]
struct Page {
    /// The repository's own path.
    path: String,
    reference: Option<String>,
    pull: Option<u64>,
}

/// Split a web page's path at the end of its repository's.
fn page(host: &str, path: &str) -> Page {
    let whole = || Page {
        path: path.to_owned(),
        ..Page::default()
    };
    let reference = |rest: &str| Some(decoded(rest)).filter(|rest| !rest.is_empty());
    let kind = |rest: &str| {
        let (kind, rest) = rest.split_once('/')?;
        matches!(kind, "tree" | "blob" | "commits" | "raw" | "blame")
            .then(|| reference(rest))
            .flatten()
    };
    // GitLab, wherever it is hosted.
    if let Some((repo, rest)) = path.split_once("/-/") {
        return Page {
            path: repo.to_owned(),
            reference: kind(rest),
            pull: None,
        };
    }
    if !matches!(host, "github.com" | "bitbucket.org" | "codeberg.org") {
        return whole();
    }
    let mut cuts = path.match_indices('/').map(|(at, _)| at);
    let Some(end) = cuts.nth(1) else {
        return whole();
    };
    let (repo, rest) = (&path[..end], &path[end + 1..]);
    let pull = || rest.strip_prefix("pull/")?.split('/').next()?.parse().ok();
    Page {
        path: repo.to_owned(),
        reference: match host {
            "github.com" => kind(rest),
            "bitbucket.org" => rest.strip_prefix("src/").and_then(reference),
            _ => rest
                .strip_prefix("src/branch/")
                .or_else(|| rest.strip_prefix("src/tag/"))
                .and_then(reference),
        },
        pull: (host == "github.com").then(pull).flatten(),
    }
}

/// `text` with a scheme, when it reads as an address without one.
fn schemed(text: &str) -> Result<String, Refusal> {
    if text.contains("://") || parts(text).is_some() {
        return Ok(text.to_owned());
    }
    if text.starts_with(['/', '~', '.']) {
        return wrong("That is a folder on this computer. Add it with Browse folder.");
    }
    let mut names = text.trim_end_matches('/').split('/');
    let first = names.next().unwrap_or_default();
    match (names.next(), names.next()) {
        (Some(_), Some(_)) if first.contains('.') => Ok(format!("https://{text}")),
        (Some(name), None) if plain(first) && plain(name) && !first.contains('.') => {
            Ok(format!("https://github.com/{text}"))
        }
        _ => Err(Refusal::Partial),
    }
}

/// Read an address out of `text`: one git takes, the link of a page about
/// the repository, `owner/name` on GitHub, or a `git clone` command.
pub fn parse(text: &str) -> Result<Address, Refusal> {
    let (address, folder, branch) = command(text.trim());
    let quotes = ['"', '\'', '`', '<', '>'];
    let address = address.trim_matches(quotes);
    let address = address.strip_prefix("git+").unwrap_or(address);
    if address.is_empty() {
        return Err(Refusal::Partial);
    }
    // git reads the first as an option, and runs what follows `ext::`.
    if address.starts_with('-') || address.contains("::") {
        return wrong("That is not a repository's address");
    }
    if address
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(Refusal::Partial);
    }
    let url = schemed(address)?;
    let Some(read) = parts(&url) else {
        return Err(Refusal::Partial);
    };
    let scheme = read.scheme.to_ascii_lowercase();
    if !SCHEMES.contains(&scheme.as_str()) {
        return wrong(format!("git cannot clone over {scheme}://"));
    }
    // SSH takes a host that starts with a dash as an option.
    if read.host.starts_with('-') || read.user.is_some_and(|user| user.starts_with('-')) {
        return wrong("That is not a repository's address");
    }
    if read.path.is_empty() || (read.host.is_empty() && scheme != "file") {
        return Err(Refusal::Partial);
    }
    let host = read.host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let web = scheme.starts_with("http");
    let known = TWINS.contains(&host);
    let found = if web {
        let path = read.path.split(['?', '#']).next().unwrap_or_default();
        page(host, path.trim_end_matches('/'))
    } else {
        Page {
            path: read.path.to_owned(),
            ..Page::default()
        }
    };
    let bare = found.path.strip_suffix(".git").unwrap_or(&found.path);
    if known && !bare.contains('/') {
        return Err(Refusal::Partial);
    }
    let name = match folder.map(|folder| folder.trim_matches(quotes)) {
        Some(folder) => folder.trim_end_matches('/').rsplit('/').next(),
        None => bare.rsplit('/').next(),
    }
    .unwrap_or_default();
    if name.is_empty() || name == "." || name == ".." {
        return wrong("That address does not name a repository");
    }
    let user = read.user.map(|user| format!("{user}@")).unwrap_or_default();
    let (url, twin) = match (known, web) {
        (true, true) => (
            format!("https://{user}{host}/{bare}.git"),
            // One with its own login is meant as it is.
            read.user
                .is_none()
                .then(|| format!("git@{host}:{bare}.git")),
        ),
        (true, false) if scheme == "ssh" => (url, Some(format!("https://{host}/{bare}.git"))),
        (false, true) => (
            format!("{scheme}://{user}{}/{}", read.host, found.path),
            None,
        ),
        _ => (url, None),
    };
    Ok(Address {
        url,
        twin,
        name: name.to_owned(),
        reference: branch
            .map(|branch| branch.trim_matches(quotes).to_owned())
            .filter(|branch| !branch.is_empty())
            .or(found.reference),
        pull: found.pull,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Address {
        parse(text).unwrap_or_else(|refusal| panic!("{text:?}: {refusal:?}"))
    }

    #[test]
    fn every_way_to_write_a_github_repository_is_the_same_one() {
        for text in [
            "https://github.com/ada/engine",
            "https://github.com/ada/engine.git",
            " https://www.GitHub.com/ada/engine/?tab=readme#usage\n",
            "http://github.com/ada/engine",
            "github.com/ada/engine",
            "ada/engine",
            "git+https://github.com/ada/engine.git",
            "$ git clone --depth 1 https://github.com/ada/engine.git && cd engine",
            "gh repo clone ada/engine",
            "<https://github.com/ada/engine/issues/4>",
        ] {
            let address = read(text);
            assert_eq!(address.url, "https://github.com/ada/engine.git", "{text}");
            assert_eq!(
                address.twin.as_deref(),
                Some("git@github.com:ada/engine.git")
            );
            assert_eq!(address.name, "engine");
            assert_eq!((address.reference, address.pull), (None, None), "{text}");
        }
    }

    #[test]
    fn other_addresses_reach_git_as_they_were_given() {
        for (text, name) in [
            ("git@git.example.com:team/app.git", "app"),
            ("ssh://git@example.com:2222/team/app.git", "app"),
            ("work:app", "app"),
            ("https://git.example.com:8443/deep/er/app.git", "app"),
            ("https://ada:key@example.com/app", "app"),
            ("git://example.com/app.git", "app"),
            ("file:///srv/git/app.git", "app"),
        ] {
            let address = read(text);
            assert_eq!((address.url.as_str(), address.name.as_str()), (text, name));
            assert_eq!(address.twin, None);
        }
        let ssh = read("git@github.com:ada/engine.git");
        assert_eq!(ssh.url, "git@github.com:ada/engine.git");
        assert_eq!(
            ssh.twin.as_deref(),
            Some("https://github.com/ada/engine.git")
        );
    }

    #[test]
    fn a_page_s_link_carries_its_branch_or_pull_request() {
        let reference = |text| read(text).reference;
        for (text, url, wanted) in [
            (
                "https://github.com/ada/engine/tree/fix/%23gears",
                "https://github.com/ada/engine.git",
                "fix/#gears",
            ),
            (
                "https://gitlab.com/group/sub/app/-/blob/main/src/a.rs?ref_type=heads",
                "https://gitlab.com/group/sub/app.git",
                "main/src/a.rs",
            ),
            (
                "https://git.example.com/group/app/-/tree/dev",
                "https://git.example.com/group/app",
                "dev",
            ),
            (
                "https://codeberg.org/ada/app/src/branch/next",
                "https://codeberg.org/ada/app.git",
                "next",
            ),
        ] {
            assert_eq!(read(text).url, url);
            assert_eq!(reference(text).as_deref(), Some(wanted));
        }
        let pull = read("https://github.com/ada/engine/pull/42/files");
        assert_eq!(
            (pull.pull, pull.url.as_str()),
            (Some(42), "https://github.com/ada/engine.git")
        );
        let command = read("git clone -b dev ada/engine my-engine");
        assert_eq!(
            (command.reference.as_deref(), command.name.as_str()),
            (Some("dev"), "my-engine")
        );
    }

    #[test]
    fn half_typed_text_is_not_an_address_yet() {
        for text in [
            "",
            "engine",
            "ada/",
            "https://",
            "https://github.com",
            "https://github.com/ada",
            "git clone",
            "two words",
        ] {
            assert_eq!(parse(text), Err(Refusal::Partial), "{text:?}");
        }
    }

    #[test]
    fn an_address_that_would_run_something_is_refused() {
        for text in [
            "--upload-pack=touch /tmp/x",
            "ext::sh -c id",
            "git clone ext::sh",
            "ssh://-oProxyCommand=id/x",
            "-oProxyCommand=id@host:x",
            "ftp://example.com/app.git",
            "~/code/app",
            "https://example.com/..",
        ] {
            assert!(
                matches!(parse(text), Err(Refusal::Wrong(_))),
                "{text:?}: {:?}",
                parse(text)
            );
        }
    }

    #[test]
    fn a_password_is_never_shown() {
        assert_eq!(shown("https://ada:key@x.com/a"), "https://ada@x.com/a");
        assert_eq!(shown("https://ghp_key@x.com/a"), "https://x.com/a");
        assert_eq!(shown("git@x.com:a"), "git@x.com:a");
        assert_eq!(shown("ssh://git@x.com/a"), "ssh://git@x.com/a");
    }

    #[test]
    fn one_repository_is_known_by_all_its_addresses() {
        let same = identity("https://github.com/Ada/Engine.git");
        assert_eq!(identity("git@github.com:ada/engine"), same);
        assert_eq!(identity("ssh://git@github.com:22/ada/engine.git"), same);
        assert_ne!(identity("https://gitlab.com/ada/engine"), same);
    }
}
