//! Which language server a file gets: the first one of its language found
//! on PATH, then in Limora's own `language-servers/bin` folder, where
//! downloaded servers will go. None are bundled.
use super::editor::ServerConfig;
use std::path::{Path, PathBuf};

/// Programs to try in order, each with its arguments.
type Servers = &'static [(&'static str, &'static [&'static str])];
/// Extensions, the LSP language id, and its servers.
const LANGUAGES: &[(&[&str], &str, Servers)] = &[
    (&["rs"], "rust", &[("rust-analyzer", &[])]),
    (
        &["py", "pyi"],
        "python",
        &[
            ("basedpyright-langserver", &["--stdio"]),
            ("pyright-langserver", &["--stdio"]),
            ("pylsp", &[]),
            ("ruff", &["server"]),
        ],
    ),
    (&["ts", "mts", "cts"], "typescript", TYPESCRIPT),
    (&["tsx"], "typescriptreact", TYPESCRIPT),
    (&["js", "mjs", "cjs"], "javascript", TYPESCRIPT),
    (&["jsx"], "javascriptreact", TYPESCRIPT),
    (&["go"], "go", &[("gopls", &[])]),
    (&["c", "h"], "c", &[("clangd", &[])]),
    (
        &["cc", "cpp", "cxx", "hpp", "hh", "hxx"],
        "cpp",
        &[("clangd", &[])],
    ),
    (&["lua"], "lua", &[("lua-language-server", &[])]),
    (
        &["sh", "bash"],
        "shellscript",
        &[("bash-language-server", &["start"])],
    ),
    (
        &["json", "jsonc"],
        "json",
        &[("vscode-json-language-server", &["--stdio"])],
    ),
    (
        &["css", "scss", "less"],
        "css",
        &[("vscode-css-language-server", &["--stdio"])],
    ),
    (
        &["html", "htm"],
        "html",
        &[("vscode-html-language-server", &["--stdio"])],
    ),
    (&["toml"], "toml", &[("taplo", &["lsp", "stdio"])]),
    (
        &["yaml", "yml"],
        "yaml",
        &[("yaml-language-server", &["--stdio"])],
    ),
    (&["zig"], "zig", &[("zls", &[])]),
    (&["nix"], "nix", &[("nil", &[]), ("nixd", &[])]),
];
const TYPESCRIPT: Servers = &[("typescript-language-server", &["--stdio"])];

/// The server for `file`, if its language has one installed.
pub(super) fn for_file(file: &Path) -> Option<ServerConfig> {
    let mut folders: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    if let Ok(root) = limora_core::default_root() {
        folders.push(root.join("language-servers/bin"));
    }
    for_file_in(file, &std::env::join_paths(folders).ok()?)
}

fn for_file_in(file: &Path, path: &std::ffi::OsStr) -> Option<ServerConfig> {
    let extension = file.extension()?.to_str()?.to_ascii_lowercase();
    let (_, language, servers) = LANGUAGES
        .iter()
        .find(|(extensions, _, _)| extensions.contains(&extension.as_str()))?;
    let (program, args) = servers.iter().find_map(|(name, args)| {
        std::env::split_paths(path)
            .map(|folder| folder.join(name))
            .find(|candidate| is_executable(candidate))
            .map(|program| (program, args))
    })?;
    let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    let mut config = ServerConfig::new(
        program.to_string_lossy(),
        file_uri(&root(&file)),
        file_uri(&file),
        *language,
    );
    config.args = args.iter().map(|a| (*a).to_owned()).collect();
    Some(config)
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// The project a file belongs to: its repository, else its folder.
fn root(file: &Path) -> PathBuf {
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
pub(super) fn uri_path(uri: &str) -> PathBuf {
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
        assert!(for_file_in(&file, &path).is_none(), "nothing installed");
        let server = bin.join("pylsp");
        std::fs::write(&server, "").unwrap();
        assert!(for_file_in(&file, &path).is_none(), "not executable");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = for_file_in(&file, &path).unwrap();
        assert_eq!(config.program, server.to_string_lossy());
        assert_eq!(config.language_id, "python");
        let repo = std::fs::canonicalize(&repo).unwrap();
        assert_eq!(config.root_uri, file_uri(&repo));
        assert!(config.root_uri.ends_with("/my%20repo"));
        assert_eq!(uri_path(&config.root_uri), repo);
        assert!(for_file_in(&repo.join("notes.txt"), &path).is_none());
    }
}
