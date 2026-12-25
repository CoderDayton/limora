use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(crate) type Outcome<T> = Result<T, String>;

pub(crate) fn valid_name(name: &str) -> Outcome<&str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Type a name.".into());
    }
    if name == "." || name == ".." {
        return Err("That name is reserved.".into());
    }
    if name.contains('/') || name.contains('\0') {
        return Err("A name cannot contain “/”.".into());
    }
    Ok(name)
}

fn taken(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn same_entry(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (a.symlink_metadata(), b.symlink_metadata()) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use nix::{
        errno::Errno,
        fcntl::{AT_FDCWD, RenameFlags, renameat2},
    };
    match renameat2(AT_FDCWD, from, AT_FDCWD, to, RenameFlags::RENAME_NOREPLACE) {
        Err(Errno::EINVAL | Errno::ENOSYS) => fs::rename(from, to),
        result => result.map_err(io::Error::from),
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

fn said(error: io::Error, doing: &str) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied => format!("Could not {doing}: permission denied."),
        io::ErrorKind::AlreadyExists => format!("Could not {doing}: the name is taken."),
        _ => format!("Could not {doing}: {error}."),
    }
}

pub(crate) fn create(parent: &Path, name: &str, folder: bool) -> Outcome<PathBuf> {
    let name = valid_name(name)?;
    let path = parent.join(name);
    if taken(&path) {
        return Err(format!("“{name}” already exists here."));
    }
    let made = if folder {
        fs::create_dir(&path)
    } else {
        fs::File::create_new(&path).map(drop)
    };
    made.map_err(|error| said(error, "create it"))?;
    Ok(path)
}

pub(crate) fn rename(path: &Path, name: &str) -> Outcome<PathBuf> {
    let name = valid_name(name)?;
    let parent = path.parent().ok_or("This cannot be renamed.")?;
    let target = parent.join(name);
    if target == path {
        return Ok(target);
    }
    let itself = same_entry(path, &target);
    if taken(&target) && !itself {
        return Err(format!("“{name}” already exists here."));
    }
    let renamed = if itself {
        fs::rename(path, &target)
    } else {
        rename_new(path, &target)
    };
    renamed.map_err(|error| said(error, "rename it"))?;
    Ok(target)
}

fn copy_name(path: &Path, attempt: usize) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let directory = path.is_dir();
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 && !directory => (&name[..dot], &name[dot..]),
        _ => (name.as_str(), ""),
    };
    match attempt {
        1 => format!("{stem} copy{extension}"),
        n => format!("{stem} copy {n}{extension}"),
    }
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    let kind = from.symlink_metadata()?.file_type();
    if kind.is_symlink() {
        let target = fs::read_link(from)?;
        return std::os::unix::fs::symlink(target, to);
    }
    if !kind.is_dir() {
        return fs::copy(from, to).map(drop);
    }
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        copy_tree(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

pub(crate) fn duplicate(path: &Path) -> Outcome<PathBuf> {
    let parent = path.parent().ok_or("This cannot be duplicated.")?;
    let target = (1..1000)
        .map(|attempt| parent.join(copy_name(path, attempt)))
        .find(|target| !taken(target))
        .ok_or("Too many copies already exist.")?;
    copy_tree(path, &target).map_err(|error| {
        if error.kind() != io::ErrorKind::AlreadyExists {
            let _ = fs::remove_dir_all(&target).or_else(|_| fs::remove_file(&target));
        }
        said(error, "duplicate it")
    })?;
    Ok(target)
}

pub(crate) fn move_into(path: &Path, folder: &Path) -> Outcome<Option<PathBuf>> {
    if path.parent() == Some(folder) {
        return Ok(None);
    }
    if folder.starts_with(path) {
        return Err("A folder cannot go inside itself.".into());
    }
    if !folder.is_dir() {
        return Err("Drop it on a folder.".into());
    }
    let name = path.file_name().ok_or("This cannot be moved.")?;
    let target = folder.join(name);
    if taken(&target) {
        return Err(format!(
            "“{}” already exists in that folder.",
            name.to_string_lossy()
        ));
    }
    match rename_new(path, &target) {
        Ok(()) => Ok(Some(target)),
        Err(error) if error.raw_os_error() == Some(18) => {
            Err("It is on another drive; move it from a file manager.".into())
        }
        Err(error) => Err(said(error, "move it")),
    }
}

pub(crate) fn trash(path: &Path) -> Outcome<()> {
    let (program, args): (_, &[&str]) = if cfg!(target_os = "macos") {
        ("/usr/bin/trash", &[])
    } else {
        ("gio", &["trash", "--"])
    };
    let status = Command::new(program)
        .args(args)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| format!("Moving to the trash needs {program}, which is not installed."))?;
    if status.success() {
        Ok(())
    } else {
        Err("Could not move it to the trash.".into())
    }
}

pub(crate) fn relative(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .map(|inner| inner.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().expect("temp dir")
    }

    #[test]
    fn names_with_slashes_or_dots_alone_are_refused() {
        assert!(valid_name("").is_err());
        assert!(valid_name("  ").is_err());
        assert!(valid_name("..").is_err());
        assert!(valid_name("a/b").is_err());
        assert_eq!(valid_name(" a.rs "), Ok("a.rs"));
    }

    #[test]
    fn create_makes_files_and_folders_and_never_overwrites() {
        let root = dir();
        let file = create(root.path(), "a.txt", false).expect("file");
        fs::write(&file, "kept").expect("write");
        assert!(create(root.path(), "a.txt", false).is_err());
        assert_eq!(fs::read_to_string(&file).expect("read"), "kept");
        assert!(create(root.path(), "src", true).expect("folder").is_dir());
    }

    #[test]
    fn rename_refuses_a_taken_name_but_allows_a_case_change() {
        let root = dir();
        let a = create(root.path(), "a.txt", false).expect("a");
        create(root.path(), "b.txt", false).expect("b");
        assert!(rename(&a, "b.txt").is_err());
        let upper = rename(&a, "A.txt").expect("case");
        assert!(upper.ends_with("A.txt"));
        assert!(rename(&upper, "c.txt").expect("plain").ends_with("c.txt"));
    }

    // A Mac's disk takes both names for one file.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn rename_never_overwrites_a_different_file_that_differs_only_in_case() {
        let root = dir();
        let lower = create(root.path(), "x.txt", false).expect("lower");
        let upper = create(root.path(), "X.txt", false).expect("upper");
        fs::write(&upper, "kept").expect("write");
        assert!(rename(&lower, "X.txt").is_err());
        assert_eq!(fs::read_to_string(&upper).expect("read"), "kept");
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn taking_a_name_never_replaces_what_appeared_there() {
        let root = dir();
        let a = create(root.path(), "a.txt", false).expect("a");
        let b = create(root.path(), "b.txt", false).expect("b");
        fs::write(&b, "kept").expect("write");
        let error = rename_new(&a, &b).expect_err("refused");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&b).expect("read"), "kept");
        assert!(a.exists());
    }

    #[test]
    fn duplicate_numbers_copies_and_keeps_the_extension() {
        let root = dir();
        let a = create(root.path(), "a.rs", false).expect("a");
        fs::write(&a, "fn a() {}").expect("write");
        let one = duplicate(&a).expect("one");
        let two = duplicate(&a).expect("two");
        assert!(one.ends_with("a copy.rs"));
        assert!(two.ends_with("a copy 2.rs"));
        assert_eq!(fs::read_to_string(two).expect("read"), "fn a() {}");
        let folder = create(root.path(), "pkg.d", true).expect("folder");
        create(&folder, "inner", false).expect("inner");
        let copy = duplicate(&folder).expect("folder copy");
        assert!(copy.ends_with("pkg.d copy"));
        assert!(copy.join("inner").is_file());
    }

    #[test]
    fn move_into_refuses_itself_its_children_and_clashes() {
        let root = dir();
        let src = create(root.path(), "src", true).expect("src");
        let inner = create(&src, "inner", true).expect("inner");
        let file = create(root.path(), "a.txt", false).expect("a");
        assert!(move_into(&src, &src).is_err());
        assert!(move_into(&src, &inner).is_err());
        assert_eq!(move_into(&file, root.path()), Ok(None));
        let moved = move_into(&file, &src).expect("moved").expect("somewhere");
        assert_eq!(moved, src.join("a.txt"));
        create(root.path(), "a.txt", false).expect("again");
        assert!(move_into(&root.path().join("a.txt"), &src).is_err());
        assert_eq!(
            move_into(&moved, root.path()),
            Err("“a.txt” already exists in that folder.".into())
        );
    }

    #[test]
    fn relative_paths_fall_back_to_the_full_path_outside_the_root() {
        let root = Path::new("/w/proj");
        assert_eq!(relative(Path::new("/w/proj/src/a.rs"), root), "src/a.rs");
        assert_eq!(relative(Path::new("/elsewhere/b"), root), "/elsewhere/b");
    }
}
