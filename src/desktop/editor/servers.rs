use super::{
    ServerConfig,
    downloads::{PYREFLY, RUST_ANALYZER, TYPESCRIPT, Tool},
};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

struct Server {
    program: &'static str,
    args: &'static [&'static str],
    tool: Option<&'static Tool>,
    search: bool,
}

const fn installed(program: &'static str, args: &'static [&'static str]) -> Server {
    Server {
        program,
        args,
        tool: None,
        search: true,
    }
}

const fn downloadable(
    program: &'static str,
    args: &'static [&'static str],
    tool: &'static Tool,
) -> Server {
    Server {
        program,
        args,
        tool: Some(tool),
        search: true,
    }
}

const fn downloaded(args: &'static [&'static str], tool: &'static Tool) -> Server {
    Server {
        program: "",
        args,
        tool: Some(tool),
        search: false,
    }
}

type Servers = &'static [Server];
static LANGUAGES: &[(&[&str], &str, Servers)] = &[
    (
        &["rs"],
        "rust",
        &[downloadable("rust-analyzer", &[], &RUST_ANALYZER)],
    ),
    (
        &["py", "pyi"],
        "python",
        &[
            installed("basedpyright-langserver", &["--stdio"]),
            installed("pyright-langserver", &["--stdio"]),
            installed("pylsp", &[]),
            downloadable("pyrefly", &["lsp"], &PYREFLY),
            installed("ruff", &["server"]),
        ],
    ),
    (&["ts", "mts", "cts"], "typescript", TYPESCRIPT_SERVERS),
    (&["tsx"], "typescriptreact", TYPESCRIPT_SERVERS),
    (&["js", "mjs", "cjs"], "javascript", TYPESCRIPT_SERVERS),
    (&["jsx"], "javascriptreact", TYPESCRIPT_SERVERS),
    (&["go"], "go", &[installed("gopls", &[])]),
    (&["c", "h"], "c", &[installed("clangd", &[])]),
    (
        &["cc", "cpp", "cxx", "hpp", "hh", "hxx"],
        "cpp",
        &[installed("clangd", &[])],
    ),
    (&["lua"], "lua", &[installed("lua-language-server", &[])]),
    (
        &["sh", "bash"],
        "shellscript",
        &[installed("bash-language-server", &["start"])],
    ),
    (&["json"], "json", JSON_SERVERS),
    // Under this name the server allows comments.
    (&["jsonc"], "jsonc", JSON_SERVERS),
    (
        &["css", "scss", "less"],
        "css",
        &[installed("vscode-css-language-server", &["--stdio"])],
    ),
    (
        &["html", "htm"],
        "html",
        &[installed("vscode-html-language-server", &["--stdio"])],
    ),
    (&["toml"], "toml", &[installed("taplo", &["lsp", "stdio"])]),
    (
        &["yaml", "yml"],
        "yaml",
        &[installed("yaml-language-server", &["--stdio"])],
    ),
    (&["zig"], "zig", &[installed("zls", &[])]),
    (
        &["nix"],
        "nix",
        &[installed("nil", &[]), installed("nixd", &[])],
    ),
];
const JSON_SERVERS: Servers = &[installed("vscode-json-language-server", &["--stdio"])];
const TYPESCRIPT_SERVERS: Servers = &[
    installed("typescript-language-server", &["--stdio"]),
    downloaded(&["--lsp", "--stdio"], &TYPESCRIPT),
];

pub(crate) struct Lookup {
    folders: Vec<PathBuf>,
    store: Option<PathBuf>,
    downloads: bool,
}

impl Lookup {
    pub(crate) fn new(downloads: bool) -> Self {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let store = super::downloads::folder();
        let mut lookup = Self::within(&path, store.clone(), downloads);
        lookup.folders.extend(store.map(|store| store.join("bin")));
        lookup
    }

    pub(crate) fn within(path: &OsStr, store: Option<PathBuf>, downloads: bool) -> Self {
        Self {
            folders: std::env::split_paths(path).collect(),
            store,
            downloads,
        }
    }

    pub(crate) fn with_project(mut self, file: &Path) -> Self {
        let project = root(file);
        let local: Vec<PathBuf> = file
            .parent()
            .into_iter()
            .flat_map(Path::ancestors)
            .take_while(|folder| folder.starts_with(&project))
            .map(|folder| folder.join("node_modules/.bin"))
            .collect();
        self.folders.splice(0..0, local);
        self
    }

    pub(crate) fn find(&self, program: &str) -> Option<PathBuf> {
        self.folders
            .iter()
            .map(|folder| folder.join(program))
            .find(|candidate| is_executable(candidate) && usable(candidate))
    }

    pub(crate) fn resolve(
        &self,
        program: &str,
        tool: Option<&'static Tool>,
        search: bool,
    ) -> Option<(PathBuf, Option<&'static Tool>)> {
        if let Some(found) = search.then(|| self.find(program)).flatten() {
            return Some((found, None));
        }
        let (tool, store) = (tool?, self.store.as_deref()?);
        if let Some(path) = tool.installed(store) {
            return Some((path, None));
        }
        if !self.downloads || !tool.available() {
            return None;
        }
        Some((tool.path(store)?, Some(tool)))
    }
}

pub(crate) fn preferred(tool: &Tool) -> Vec<&'static str> {
    let earlier = LANGUAGES.iter().find_map(|(_, _, servers)| {
        let at = servers
            .iter()
            .position(|server| server.tool.is_some_and(|own| std::ptr::eq(own, tool)))?;
        Some(
            servers[..=at]
                .iter()
                .filter(|server| server.search)
                .map(|server| server.program)
                .collect(),
        )
    });
    earlier.unwrap_or_else(|| vec![tool.name])
}

pub(crate) fn for_file(file: &Path, downloads: bool) -> Option<ServerConfig> {
    for_file_with(file, &Lookup::new(downloads))
}

fn for_file_with(file: &Path, lookup: &Lookup) -> Option<ServerConfig> {
    let extension = file.extension()?.to_str()?.to_ascii_lowercase();
    let (_, language, servers) = LANGUAGES
        .iter()
        .find(|(extensions, _, _)| extensions.contains(&extension.as_str()))?;
    let (program, args, install) = servers.iter().find_map(|server| {
        let (program, install) = lookup.resolve(server.program, server.tool, server.search)?;
        Some((program, server.args, install))
    })?;
    let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    let mut config = ServerConfig::new(
        program.to_string_lossy(),
        file_uri(&root(&file)),
        file_uri(&file),
        *language,
    );
    config.args = args.iter().map(|a| (*a).to_owned()).collect();
    config.install = install;
    Some(config)
}

fn usable(program: &Path) -> bool {
    let proxy = std::fs::canonicalize(program)
        .is_ok_and(|real| real.file_name().is_some_and(|name| name == "rustup"));
    !proxy
        || std::process::Command::new(program)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
}

pub(crate) fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// The project a file belongs to: its repository, else its folder.
pub(crate) fn root(file: &Path) -> PathBuf {
    let folder = file.parent().unwrap_or(file);
    folder
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(folder)
        .to_owned()
}

/// A `file://` URI, with anything outside the unreserved set escaped.
fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// The path a `file://` URI from [`file_uri`] names.
pub(crate) fn uri_path(uri: &str) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let rest = uri.strip_prefix("file://").unwrap_or(uri).as_bytes();
    let mut bytes = Vec::with_capacity(rest.len());
    let mut at = 0;
    while at < rest.len() {
        let hex = rest
            .get(at + 1..at + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (rest[at], hex) {
            (b'%', Some(byte)) => {
                bytes.push(byte);
                at += 3;
            }
            (byte, _) => {
                bytes.push(byte);
                at += 1;
            }
        }
    }
    PathBuf::from(std::ffi::OsString::from_vec(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_gets_the_first_server_on_path_and_its_repository() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("bin");
        let repo = temp.path().join("my repo");
        std::fs::create_dir_all(bin.join("x")).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let file = repo.join("src/main.py");
        std::fs::write(&file, "").unwrap();
        let path = std::ffi::OsString::from(bin.as_os_str());
        let find = |file: &Path| for_file_with(file, &Lookup::within(&path, None, false));
        assert!(find(&file).is_none(), "nothing installed");
        let server = bin.join("pylsp");
        std::fs::write(&server, "").unwrap();
        assert!(find(&file).is_none(), "not executable");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = find(&file).unwrap();
        assert_eq!(config.program, server.to_string_lossy());
        assert_eq!(config.language_id, "python");
        let repo = std::fs::canonicalize(&repo).unwrap();
        assert_eq!(config.root_uri, file_uri(&repo));
        assert!(config.root_uri.ends_with("/my%20repo"));
        assert_eq!(uri_path(&config.root_uri), repo);
        assert!(find(&repo.join("notes.txt")).is_none());
        assert!(config.install.is_none());
    }

    fn executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn installed_servers_a_download_stands_in_for() {
        use super::super::downloads::{PYREFLY, RUFF, RUST_ANALYZER, TYPESCRIPT};
        assert_eq!(
            preferred(&PYREFLY),
            [
                "basedpyright-langserver",
                "pyright-langserver",
                "pylsp",
                "pyrefly"
            ]
        );
        assert_eq!(preferred(&TYPESCRIPT), ["typescript-language-server"]);
        assert_eq!(preferred(&RUST_ANALYZER), ["rust-analyzer"]);
        assert_eq!(preferred(&RUFF), ["ruff"]);
    }

    #[test]
    fn a_project_s_own_programs_never_start_as_servers() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("web");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let file = repo.join("src/app.ts");
        executable(&file);
        let bin = temp.path().join("bin");
        executable(&bin.join("typescript-language-server"));
        let local = repo.join("node_modules/.bin/typescript-language-server");
        executable(&local);
        let lookup = Lookup::within(bin.as_os_str(), None, false);
        let config = for_file_with(&file, &lookup).unwrap();
        let system = bin.join("typescript-language-server");
        assert_eq!(config.program, system.to_string_lossy());
        assert_eq!(config.language_id, "typescript");
        let project = lookup.with_project(&file);
        assert_eq!(project.find("typescript-language-server"), Some(local));
    }

    #[test]
    fn a_missing_server_is_downloaded_only_when_allowed() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("main.py");
        std::fs::write(&file, "").unwrap();
        let ruff = temp.path().join("bin/ruff");
        executable(&ruff);
        let path = std::ffi::OsString::from(ruff.parent().unwrap());
        let store = temp.path().join("store");
        let lookup = |downloads| Lookup::within(&path, Some(store.clone()), downloads);
        let config = for_file_with(&file, &lookup(true)).unwrap();
        assert!(config.program.ends_with("pyrefly/1.5.0/pyrefly"));
        assert_eq!(config.args, ["lsp"]);
        assert!(config.install.is_some());
        let offline = for_file_with(&file, &lookup(false)).unwrap();
        assert_eq!(offline.program, ruff.to_string_lossy());
        executable(&store.join("pyrefly/1.5.0/pyrefly"));
        let ready = for_file_with(&file, &lookup(false)).unwrap();
        assert!(ready.program.ends_with("pyrefly/1.5.0/pyrefly"));
        assert!(ready.install.is_none());
    }
}
