use super::servers::{Lookup, is_executable, preferred};
use anyhow::{Context as _, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufReader, Read},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, LazyLock, Mutex},
};

#[derive(Debug)]
pub(crate) struct Tool {
    pub name: &'static str,
    pub label: &'static str,
    pub role: &'static str,
    pub version: &'static str,
    builds: &'static [Build],
}

#[derive(Debug)]
struct Build {
    os: &'static str,
    arch: &'static str,
    url: &'static str,
    sha256: &'static str,
    size: u64,
    archive: Archive,
    binary: &'static str,
}

#[derive(Clone, Copy, Debug)]
enum Archive {
    Gzip,
    TarGz,
}

pub(crate) static RUST_ANALYZER: Tool = Tool {
    name: "rust-analyzer",
    label: "rust-analyzer",
    role: "Rust",
    version: "2026-11-23",
    builds: &[
        Build {
            os: "linux",
            arch: "x86_64",
            url: "https://github.com/rust-lang/rust-analyzer/releases/download/2026-11-23/rust-analyzer-x86_64-unknown-linux-gnu.gz",
            sha256: "99748126069cc1360e2729e45ae7b563a2b885def41c0d600de8e5977a7adf13",
            size: 15_737_791,
            archive: Archive::Gzip,
            binary: "rust-analyzer",
        },
        Build {
            os: "linux",
            arch: "aarch64",
            url: "https://github.com/rust-lang/rust-analyzer/releases/download/2026-11-23/rust-analyzer-aarch64-unknown-linux-gnu.gz",
            sha256: "cf7e9c2cd34540da92473d47f0866c9515425da01116e7aaca988c9b19408285",
            size: 15_161_142,
            archive: Archive::Gzip,
            binary: "rust-analyzer",
        },
        Build {
            os: "macos",
            arch: "aarch64",
            url: "https://github.com/rust-lang/rust-analyzer/releases/download/2026-11-23/rust-analyzer-aarch64-apple-darwin.gz",
            sha256: "9d996784c9bc811642edd9d993c8c85e12c7111463a8e426d5e74c27da1bc0a5",
            size: 14_346_545,
            archive: Archive::Gzip,
            binary: "rust-analyzer",
        },
    ],
};

pub(crate) static TYPESCRIPT: Tool = Tool {
    name: "typescript",
    label: "TypeScript",
    role: "JavaScript and TypeScript",
    version: "7.0.2",
    builds: &[
        Build {
            os: "linux",
            arch: "x86_64",
            url: "https://registry.npmjs.org/@typescript/typescript-linux-x64/-/typescript-linux-x64-7.0.2.tgz",
            sha256: "7ecad6f67377e831856367ab062ef394f21506a611405bf8ac0ff039348637d3",
            size: 9_669_334,
            archive: Archive::TarGz,
            binary: "package/lib/tsc",
        },
        Build {
            os: "linux",
            arch: "aarch64",
            url: "https://registry.npmjs.org/@typescript/typescript-linux-arm64/-/typescript-linux-arm64-7.0.2.tgz",
            sha256: "c83d931ac9dd7549cde6e71246aa9d6a9812843023df3e277fe3b5dcf41dd0ea",
            size: 8_900_516,
            archive: Archive::TarGz,
            binary: "package/lib/tsc",
        },
        Build {
            os: "macos",
            arch: "aarch64",
            url: "https://registry.npmjs.org/@typescript/typescript-darwin-arm64/-/typescript-darwin-arm64-7.0.2.tgz",
            sha256: "902e2fe1cf0799198ef902c6b8c310a450fef629a6baba41d45641ef75c04ebd",
            size: 9_270_373,
            archive: Archive::TarGz,
            binary: "package/lib/tsc",
        },
    ],
};

pub(crate) static PYREFLY: Tool = Tool {
    name: "pyrefly",
    label: "Pyrefly",
    role: "Python",
    version: "1.5.0",
    builds: &[
        Build {
            os: "linux",
            arch: "x86_64",
            url: "https://github.com/facebook/pyrefly/releases/download/1.5.0/pyrefly-linux-x86_64.tar.gz",
            sha256: "9ed9fe93a035c94aaf0934ec4246955b340d13031b01731b4d30091a19a5138c",
            size: 17_293_525,
            archive: Archive::TarGz,
            binary: "pyrefly",
        },
        Build {
            os: "linux",
            arch: "aarch64",
            url: "https://github.com/facebook/pyrefly/releases/download/1.5.0/pyrefly-linux-arm64.tar.gz",
            sha256: "352e46f708963b23545a009a23c2f4e471e14f8d1bf08c0900e1e08b346893b5",
            size: 15_903_547,
            archive: Archive::TarGz,
            binary: "pyrefly",
        },
        Build {
            os: "macos",
            arch: "aarch64",
            url: "https://github.com/facebook/pyrefly/releases/download/1.5.0/pyrefly-macos-arm64.tar.gz",
            sha256: "c8637fd8ef859facbe70a647ce77fa82b26394d49b5f37c0246fb22b7b5b265e",
            size: 15_472_477,
            archive: Archive::TarGz,
            binary: "pyrefly",
        },
    ],
};

pub(crate) static RUFF: Tool = Tool {
    name: "ruff",
    label: "Ruff",
    role: "Python formatting",
    version: "0.17.6",
    builds: &[
        Build {
            os: "linux",
            arch: "x86_64",
            url: "https://github.com/astral-sh/ruff/releases/download/0.17.6/ruff-x86_64-unknown-linux-gnu.tar.gz",
            sha256: "94b33791f48cd54ab35ad673a443a5c001d3e6d87effeaba9899070b700d45f3",
            size: 10_250_218,
            archive: Archive::TarGz,
            binary: "ruff-x86_64-unknown-linux-gnu/ruff",
        },
        Build {
            os: "linux",
            arch: "aarch64",
            url: "https://github.com/astral-sh/ruff/releases/download/0.17.6/ruff-aarch64-unknown-linux-gnu.tar.gz",
            sha256: "d4eea36ee6228f6c6bbcf0aea4ebf66fe0e595eedc6cffe628d7b8ba3623390f",
            size: 9_747_726,
            archive: Archive::TarGz,
            binary: "ruff-aarch64-unknown-linux-gnu/ruff",
        },
        Build {
            os: "macos",
            arch: "aarch64",
            url: "https://github.com/astral-sh/ruff/releases/download/0.17.6/ruff-aarch64-apple-darwin.tar.gz",
            sha256: "72a886253072cd1bb6a5978a33a5a7add848ee315a8b0f1589f164a11c26328d",
            size: 9_496_139,
            archive: Archive::TarGz,
            binary: "ruff-aarch64-apple-darwin/ruff",
        },
    ],
};

pub(crate) static OXFMT: Tool = Tool {
    name: "oxfmt",
    label: "Oxfmt",
    role: "Formatting for web files",
    version: "0.80.0",
    builds: &[
        Build {
            os: "linux",
            arch: "x86_64",
            url: "https://github.com/oxc-project/oxc/releases/download/oxfmt_v0.80.0/oxfmt-x86_64-unknown-linux-gnu.tar.gz",
            sha256: "e393d1d65cff7f051cc5eb21fca7e29691dd4e9fdbb9bde09f73cd50cd8ec22d",
            size: 3_345_665,
            archive: Archive::TarGz,
            binary: "oxfmt-x86_64-unknown-linux-gnu",
        },
        Build {
            os: "linux",
            arch: "aarch64",
            url: "https://github.com/oxc-project/oxc/releases/download/oxfmt_v0.80.0/oxfmt-aarch64-unknown-linux-gnu.tar.gz",
            sha256: "5170d9c9072c1e2da6970524306aeccd107aa1d237f81cff5e2a6011844fb483",
            size: 3_109_510,
            archive: Archive::TarGz,
            binary: "oxfmt-aarch64-unknown-linux-gnu",
        },
        Build {
            os: "macos",
            arch: "aarch64",
            url: "https://github.com/oxc-project/oxc/releases/download/oxfmt_v0.80.0/oxfmt-aarch64-apple-darwin.tar.gz",
            sha256: "32a03838f50d2417b55eae71226c940da9d7964b77e49648a51957795527b479",
            size: 2_901_912,
            archive: Archive::TarGz,
            binary: "oxfmt-aarch64-apple-darwin",
        },
    ],
};

pub(crate) static TOOLS: [&Tool; 5] = [&RUST_ANALYZER, &TYPESCRIPT, &PYREFLY, &RUFF, &OXFMT];

type Failures = HashMap<&'static str, Arc<Mutex<Option<String>>>>;
static FAILURES: LazyLock<Mutex<Failures>> = LazyLock::new(Default::default);
static FETCHING: LazyLock<Mutex<HashSet<&'static str>>> = LazyLock::new(Default::default);

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum State {
    System(PathBuf),
    Downloaded(u64),
    Downloading,
    Missing,
}

#[derive(Clone, Debug)]
pub(crate) struct Overview {
    pub tool: &'static Tool,
    pub state: State,
}

pub(crate) fn overview() -> Vec<Overview> {
    let lookup = Lookup::new(false);
    let store = folder();
    TOOLS
        .iter()
        .map(|&tool| {
            let system = preferred(tool)
                .into_iter()
                .find_map(|program| lookup.find(program));
            let downloaded = store.as_deref().and_then(|store| {
                tool.installed(store)
                    .map(|_| size_of(&store.join(tool.name)))
            });
            let state = match (system, downloaded) {
                (Some(path), _) => State::System(path),
                (None, Some(size)) => State::Downloaded(size),
                _ if FETCHING.lock().unwrap().contains(tool.name) => State::Downloading,
                _ => State::Missing,
            };
            Overview { tool, state }
        })
        .collect()
}

pub(crate) fn remove(tool: &'static Tool) -> Result<()> {
    let store = folder().context("no data folder")?;
    std::fs::remove_dir_all(store.join(tool.name))?;
    retry(tool);
    Ok(())
}

fn size_of(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| size_of(&entry.path()))
        .sum()
}

pub(crate) fn megabytes(bytes: u64) -> String {
    let mb = bytes as f64 / 1_000_000.;
    if mb >= 10. {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

pub(crate) fn folder() -> Option<PathBuf> {
    limora_core::default_root()
        .ok()
        .map(|root| root.join("language-servers"))
}

impl Tool {
    fn build(&self) -> Option<&Build> {
        use std::env::consts::{ARCH, OS};
        self.builds
            .iter()
            .find(|build| build.os == OS && build.arch == ARCH)
    }

    pub(crate) fn available(&self) -> bool {
        self.build().is_some()
    }

    fn dir(&self, store: &Path) -> PathBuf {
        store.join(self.name).join(self.version)
    }

    pub(crate) fn path(&self, store: &Path) -> Option<PathBuf> {
        Some(self.dir(store).join(self.build()?.binary))
    }

    pub(crate) fn installed(&self, store: &Path) -> Option<PathBuf> {
        self.path(store).filter(|path| is_executable(path))
    }
}

pub(crate) fn install(tool: &'static Tool) -> Result<PathBuf> {
    let slot = FAILURES
        .lock()
        .unwrap()
        .entry(tool.name)
        .or_default()
        .clone();
    let mut failure = slot.lock().unwrap();
    let store = folder().context("no data folder")?;
    if let Some(path) = tool.installed(&store) {
        return Ok(path);
    }
    if let Some(error) = failure.as_ref() {
        bail!("{error}");
    }
    FETCHING.lock().unwrap().insert(tool.name);
    let fetched = fetch(tool, &store);
    FETCHING.lock().unwrap().remove(tool.name);
    fetched.inspect_err(|error| *failure = Some(format!("{error:#}")))
}

pub(crate) fn retry(tool: &'static Tool) {
    if let Some(slot) = FAILURES.lock().unwrap().get(tool.name)
        && let Ok(mut failure) = slot.try_lock()
    {
        *failure = None;
    }
}

pub(crate) fn source(program: &Path) -> String {
    let store = folder().unwrap_or_default();
    let downloaded = TOOLS
        .iter()
        .find(|tool| program.starts_with(tool.dir(&store)));
    if let Some(tool) = downloaded {
        return format!("Downloaded by Limora · {}", tool.version);
    }
    if program
        .components()
        .any(|part| part.as_os_str() == "node_modules")
    {
        return "The project's node_modules".to_owned();
    }
    "Installed on this system".to_owned()
}

fn fetch(tool: &'static Tool, base: &Path) -> Result<PathBuf> {
    let build = tool.build().context("no download for this system")?;
    let target = base.join(tool.name).join(tool.version);
    let staging = base.join(format!(".staging-{}-{}", tool.name, std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let placed = place(build, &staging, &target);
    let _ = std::fs::remove_dir_all(&staging);
    placed?;
    prune(&base.join(tool.name), tool.version);
    Ok(target.join(build.binary))
}

fn place(build: &Build, staging: &Path, target: &Path) -> Result<()> {
    let download = staging.join("download");
    get(build.url, &download)?;
    verify(&download, build.size, build.sha256)?;
    let tree = staging.join("tree");
    unpack(&download, build.archive, build.binary, &tree)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let _ = std::fs::remove_dir_all(target);
    std::fs::rename(&tree, target)?;
    Ok(())
}

fn get(url: &str, to: &Path) -> Result<()> {
    let output = Command::new("curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--retry",
            "2",
            "--connect-timeout",
            "20",
            "-m",
            "900",
            "-o",
        ])
        .arg(to)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .context("curl is not installed")?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        let error = error.lines().last().unwrap_or("download failed").trim();
        bail!("{}", error.trim_start_matches("curl: "));
    }
    Ok(())
}

fn verify(file: &Path, size: u64, sha256: &str) -> Result<()> {
    let mut hash = Sha256::new();
    let mut source = File::open(file)?;
    let mut buffer = vec![0; 64 * 1024];
    let mut read = 0;
    loop {
        let count = source.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        read += count as u64;
    }
    ensure!(read == size, "the download was {read} bytes, not {size}");
    ensure!(
        hex(&hash.finalize()) == sha256,
        "the download does not match its checksum"
    );
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unpack(archive: &Path, kind: Archive, binary: &str, into: &Path) -> Result<()> {
    std::fs::create_dir_all(into)?;
    let mut reader = flate2::read::GzDecoder::new(BufReader::new(File::open(archive)?));
    match kind {
        Archive::Gzip => {
            std::io::copy(&mut reader, &mut File::create(into.join(binary))?)?;
        }
        Archive::TarGz => tar::Archive::new(reader).unpack(into)?,
    }
    let binary = into.join(binary);
    ensure!(binary.is_file(), "the download has no {}", binary.display());
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn prune(folder: &Path, keep: &str) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name() != keep {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha256(file: &Path) -> String {
        hex(&Sha256::digest(std::fs::read(file).unwrap()))
    }

    #[test]
    fn a_download_must_match_its_size_and_checksum() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("download");
        std::fs::write(&file, b"server").unwrap();
        let sum = sha256(&file);
        assert!(verify(&file, 6, &sum).is_ok());
        assert!(verify(&file, 7, &sum).is_err());
        assert!(verify(&file, 6, &"0".repeat(64)).is_err());
    }

    #[test]
    fn archives_unpack_with_an_executable_binary() {
        let temp = tempfile::tempdir().unwrap();
        let tarball = temp.path().join("tool.tar.gz");
        let gzip = flate2::write::GzEncoder::new(
            File::create(&tarball).unwrap(),
            flate2::Compression::fast(),
        );
        let mut builder = tar::Builder::new(gzip);
        let mut header = tar::Header::new_gnu();
        header.set_size(2);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "tool-x/tool", &b"#!"[..])
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();
        let tree = temp.path().join("tree");
        unpack(&tarball, Archive::TarGz, "tool-x/tool", &tree).unwrap();
        assert!(is_executable(&tree.join("tool-x/tool")));
        let missing = unpack(&tarball, Archive::TarGz, "other", &temp.path().join("t2"));
        assert!(missing.is_err());
    }

    #[test]
    fn pruning_keeps_only_the_pinned_version() {
        let temp = tempfile::tempdir().unwrap();
        for version in ["1.0.0", "2.0.0"] {
            std::fs::create_dir_all(temp.path().join(version)).unwrap();
        }
        prune(temp.path(), "2.0.0");
        assert!(!temp.path().join("1.0.0").exists());
        assert!(temp.path().join("2.0.0").exists());
    }
}
