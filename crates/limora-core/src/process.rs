//! What the system says about itself and other processes: `/proc` on Linux,
//! `libproc` and `sysctl` on macOS. Everything is best effort; a process that is gone
//! or belongs to someone else gives nothing.

pub use system::{
    arguments, booted, cwd, environment, foreground_group, memory, parent, stdio_on, user,
};

#[cfg(not(target_os = "macos"))]
mod system {
    use std::fs;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use crate::agents::stat_field;

    /// Its command line, each argument ended by a NUL.
    pub fn arguments(pid: u32) -> Option<Vec<u8>> {
        fs::read(format!("/proc/{pid}/cmdline")).ok()
    }

    /// The variables it started with, each ended by a NUL.
    pub fn environment(pid: u32) -> Option<Vec<u8>> {
        fs::read(format!("/proc/{pid}/environ")).ok()
    }

    pub fn cwd(pid: u32) -> Option<PathBuf> {
        fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }

    pub fn parent(pid: u32) -> Option<u32> {
        stat_field(&stat(pid)?, 1)?.parse().ok()
    }

    /// The process group in front on its terminal.
    pub fn foreground_group(pid: u32) -> Option<u32> {
        front(&stat(pid)?)
    }

    pub fn user(pid: u32) -> Option<u32> {
        Some(fs::metadata(format!("/proc/{pid}")).ok()?.uid())
    }

    /// Whether its input, output and errors all are the terminal `tty`.
    pub fn stdio_on(pid: u32, tty: &Path) -> bool {
        (0..3).all(|fd| fs::read_link(format!("/proc/{pid}/fd/{fd}")).is_ok_and(|to| to == tty))
    }

    /// When this machine started, to within a second.
    pub fn booted() -> Option<SystemTime> {
        let stat = fs::read_to_string("/proc/stat").ok()?;
        let seconds = stat.lines().find_map(|line| line.strip_prefix("btime "))?;
        Some(UNIX_EPOCH + Duration::from_secs(seconds.trim().parse().ok()?))
    }

    /// This machine's memory in bytes.
    pub fn memory() -> Option<usize> {
        let info = fs::read_to_string("/proc/meminfo").ok()?;
        let total = info
            .lines()
            .find_map(|line| line.strip_prefix("MemTotal:"))?;
        let kib: usize = total.split_whitespace().next()?.parse().ok()?;
        Some(kib * 1024)
    }

    fn stat(pid: u32) -> Option<String> {
        fs::read_to_string(format!("/proc/{pid}/stat")).ok()
    }

    fn front(stat: &str) -> Option<u32> {
        let group: i64 = stat_field(stat, 5)?.parse().ok()?;
        u32::try_from(group).ok().filter(|group| *group > 0)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn foreground_group_reads_past_a_name_with_brackets() {
            let stat = "1234 (my (odd) prog) S 1 1234 1234 34816 5678 4194560 0 0";
            assert_eq!(front(stat), Some(5678));
            assert_eq!(front("1 (init) S 0 1 1 0 -1 4194560"), None);
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::ffi::{OsStr, c_int, c_void};
    use std::mem::{MaybeUninit, size_of};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use nix::libc;

    /// Its command line, each argument ended by a NUL.
    pub fn arguments(pid: u32) -> Option<Vec<u8>> {
        Some(super::split_arguments(&started_with(pid)?)?.0.to_vec())
    }

    /// The variables it started with, each ended by a NUL.
    pub fn environment(pid: u32) -> Option<Vec<u8>> {
        Some(super::split_arguments(&started_with(pid)?)?.1.to_vec())
    }

    pub fn cwd(pid: u32) -> Option<PathBuf> {
        // SAFETY: plain numbers and bytes, for which any contents are valid.
        let folders: libc::proc_vnodepathinfo = unsafe { about(pid, libc::PROC_PIDVNODEPATHINFO) }?;
        path(&folders.pvi_cdir)
    }

    pub fn parent(pid: u32) -> Option<u32> {
        Some(basics(pid)?.pbi_ppid)
    }

    /// The process group in front on its terminal.
    pub fn foreground_group(pid: u32) -> Option<u32> {
        let group = basics(pid)?.e_tpgid;
        (group > 0 && i32::try_from(group).is_ok()).then_some(group)
    }

    pub fn user(pid: u32) -> Option<u32> {
        Some(basics(pid)?.pbi_uid)
    }

    /// Whether its input, output and errors all are the terminal `tty`.
    pub fn stdio_on(pid: u32, tty: &Path) -> bool {
        (0..3).all(|fd| open_file(pid, fd).is_some_and(|file| file == tty))
    }

    /// When this machine started.
    pub fn booted() -> Option<SystemTime> {
        // SAFETY: plain numbers.
        let time: libc::timeval = unsafe { value([libc::CTL_KERN, libc::KERN_BOOTTIME]) }?;
        Some(UNIX_EPOCH + Duration::from_secs(time.tv_sec.try_into().ok()?))
    }

    /// This machine's memory in bytes.
    pub fn memory() -> Option<usize> {
        // SAFETY: a plain number.
        let bytes: u64 = unsafe { value([libc::CTL_HW, libc::HW_MEMSIZE]) }?;
        usize::try_from(bytes).ok()
    }

    /// # Safety
    /// `T` must be what `name` answers with, valid whatever its bytes.
    unsafe fn value<T>(mut name: [c_int; 2]) -> Option<T> {
        let mut value = MaybeUninit::<T>::zeroed();
        let mut length = size_of::<T>();
        // SAFETY: `value` has `length` bytes to write to.
        let done = unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                name.len() as u32,
                value.as_mut_ptr().cast(),
                &mut length,
                ptr::null_mut(),
                0,
            )
        };
        // SAFETY: filled whole, and any contents are valid.
        (done == 0 && length == size_of::<T>()).then(|| unsafe { value.assume_init() })
    }

    fn basics(pid: u32) -> Option<libc::proc_bsdinfo> {
        // SAFETY: plain numbers and bytes, for which any contents are valid.
        unsafe { about(pid, libc::PROC_PIDTBSDINFO) }
    }

    /// # Safety
    /// `T` must be the structure `flavor` fills, valid whatever its bytes.
    unsafe fn about<T>(pid: u32, flavor: c_int) -> Option<T> {
        let mut info = MaybeUninit::<T>::zeroed();
        let size = size_of::<T>() as c_int;
        let pid = c_int::try_from(pid).ok()?;
        // SAFETY: `info` has `size` bytes to write to.
        let filled = unsafe { libc::proc_pidinfo(pid, flavor, 0, info.as_mut_ptr().cast(), size) };
        // SAFETY: filled whole, and any contents are valid.
        (filled == size).then(|| unsafe { info.assume_init() })
    }

    /// `vnode_fdinfowithpath` in `<sys/proc_info.h>`, which libc leaves out.
    #[repr(C)]
    struct OpenFile {
        flags: u32,
        status: u32,
        offset: i64,
        kind: i32,
        guard: u32,
        vnode: libc::vnode_info_path,
    }
    const PROC_PIDFDVNODEPATHINFO: c_int = 2;

    fn open_file(pid: u32, fd: c_int) -> Option<PathBuf> {
        let mut file = MaybeUninit::<OpenFile>::zeroed();
        let size = size_of::<OpenFile>() as c_int;
        let pid = c_int::try_from(pid).ok()?;
        let into: *mut c_void = file.as_mut_ptr().cast();
        // SAFETY: `file` has `size` bytes to write to.
        let filled = unsafe { libc::proc_pidfdinfo(pid, fd, PROC_PIDFDVNODEPATHINFO, into, size) };
        if filled != size {
            return None;
        }
        // SAFETY: filled whole; plain numbers and bytes.
        path(&unsafe { file.assume_init() }.vnode)
    }

    fn path(vnode: &libc::vnode_info_path) -> Option<PathBuf> {
        let bytes: Vec<u8> = vnode
            .vip_path
            .iter()
            .flatten()
            .map(|&byte| byte as u8)
            .take_while(|&byte| byte != 0)
            .collect();
        (!bytes.is_empty()).then(|| OsStr::from_bytes(&bytes).into())
    }

    /// What `KERN_PROCARGS2` keeps of the start of a process.
    fn started_with(pid: u32) -> Option<Vec<u8>> {
        let mut name = [
            libc::CTL_KERN,
            libc::KERN_PROCARGS2,
            c_int::try_from(pid).ok()?,
        ];
        let mut ask = |into: *mut c_void, length: &mut usize| {
            // SAFETY: `into` is null, to ask for the length, or has `length`
            // bytes to write to.
            unsafe {
                libc::sysctl(
                    name.as_mut_ptr(),
                    name.len() as u32,
                    into,
                    length,
                    ptr::null_mut(),
                    0,
                ) == 0
            }
        };
        let mut length = 0;
        if !ask(ptr::null_mut(), &mut length) {
            return None;
        }
        let mut bytes = vec![0_u8; length];
        if !ask(bytes.as_mut_ptr().cast(), &mut length) {
            return None;
        }
        bytes.truncate(length);
        Some(bytes)
    }
}

/// The arguments and the variables in `KERN_PROCARGS2`'s answer: the number
/// of arguments, the program's path, NULs up to a word's end, the arguments,
/// then the variables up to an empty one.
#[cfg(any(target_os = "macos", test))]
fn split_arguments(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (count, rest) = bytes.split_first_chunk::<4>()?;
    let count = usize::try_from(i32::from_ne_bytes(*count)).ok()?;
    let path = rest.iter().position(|&byte| byte == 0)?;
    let padding = rest[path..].iter().position(|&byte| byte != 0)?;
    let rest = &rest[path + padding..];
    let arguments: usize = rest
        .split_inclusive(|&byte| byte == 0)
        .take(count)
        .map(<[u8]>::len)
        .sum();
    let (arguments, rest) = rest.split_at(arguments);
    let variables = rest
        .split_inclusive(|&byte| byte == 0)
        .take_while(|variable| *variable != [0])
        .map(<[u8]>::len)
        .sum();
    Some((arguments, &rest[..variables]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_known() {
        let pid = std::process::id();
        let first = std::env::args().next().unwrap();
        assert!(arguments(pid).unwrap().starts_with(first.as_bytes()));
        assert_eq!(cwd(pid), std::env::current_dir().ok());
        assert_eq!(parent(pid), Some(std::os::unix::process::parent_id()));
        assert_eq!(user(pid), Some(nix::unistd::getuid().as_raw()));
        assert!(booted().unwrap() < std::time::SystemTime::now());
        assert!(memory().unwrap() > 256 << 20);
    }

    #[test]
    fn a_macos_answer_splits_into_arguments_and_variables() {
        let mut bytes = 3_i32.to_ne_bytes().to_vec();
        bytes.extend(b"/usr/bin/env\0\0\0\0claude\0\0--resume\0HOME=/Users/u\0A=\0\0junk\0");
        let (arguments, variables) = split_arguments(&bytes).unwrap();
        assert_eq!(arguments, b"claude\0\0--resume\0");
        assert_eq!(variables, b"HOME=/Users/u\0A=\0");
        assert!(split_arguments(b"\x01\0").is_none());
    }
}
