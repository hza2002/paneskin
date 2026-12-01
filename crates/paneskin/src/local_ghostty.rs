//! Identify local Ghostty receivers by their controlling terminal and process ancestry.

use std::ffi::OsStr;
use std::fs;
use std::mem::{MaybeUninit, size_of};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

const GHOSTTY: &str = "/Applications/Ghostty.app/Contents/MacOS/ghostty";
const MAX_PARENT_HOPS: usize = 8;

pub(super) fn owns_tmux_client(pid: u32, created: u64, tty: &str) -> bool {
    inspect(pid, created, Path::new(tty)).unwrap_or(false)
}

fn inspect(pid: u32, created: u64, tty: &Path) -> Option<bool> {
    let pid = libc::pid_t::try_from(pid).ok().filter(|&pid| pid > 1)?;
    // SAFETY: geteuid takes no input and reads only the current process's UID.
    let uid = unsafe { libc::geteuid() };
    let client = process_info::<libc::proc_bsdinfo>(pid, libc::PROC_PIDTBSDINFO)?;
    let age_at_attach = created.checked_sub(client.pbi_start_tvsec)?;
    if client.pbi_uid != uid
        || age_at_attach > 10
        || executable(pid)?.file_name() != Some(OsStr::new("tmux"))
    {
        return Some(false);
    }
    if tty.parent()? != Path::new("/dev") || !tty.file_name()?.as_bytes().starts_with(b"tty") {
        return Some(false);
    }
    let tty = fs::symlink_metadata(tty).ok()?;
    if !tty.file_type().is_char_device() || tty.rdev() != u64::from(client.e_tdev) {
        return Some(false);
    }

    ghostty_parent(client.pbi_ppid, uid)
}

pub(crate) fn owned_terminal_is_local() -> bool {
    inspect_direct().unwrap_or(false)
}

fn inspect_direct() -> Option<bool> {
    // SAFETY: geteuid and getpid take no input and read this process's identity.
    let (uid, pid) = unsafe { (libc::geteuid(), libc::getpid()) };
    let process = process_info::<libc::proc_bsdinfo>(pid, libc::PROC_PIDTBSDINFO)?;
    if process.pbi_uid != uid
        || tty_device(libc::STDIN_FILENO)? != process.e_tdev
        || tty_device(libc::STDOUT_FILENO)? != process.e_tdev
    {
        return Some(false);
    }
    ghostty_parent(process.pbi_ppid, uid)
}

fn tty_device(fd: libc::c_int) -> Option<u32> {
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat receives a writable output buffer for its declared struct.
    if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: successful fstat initialized the record.
    let stat = unsafe { stat.assume_init() };
    if (stat.st_mode & libc::S_IFMT) != libc::S_IFCHR {
        return None;
    }
    u32::try_from(stat.st_rdev).ok()
}

fn ghostty_parent(mut parent: u32, uid: u32) -> Option<bool> {
    for _ in 0..MAX_PARENT_HOPS {
        let pid = libc::pid_t::try_from(parent).ok().filter(|&pid| pid > 1)?;
        // The system login intermediary can have effective UID 0, so ask
        // for the public short process record, which contains no tty details.
        let process = process_info::<libc::proc_bsdshortinfo>(pid, libc::PROC_PIDT_SHORTBSDINFO)?;
        let exe = executable(pid)?;
        if exe == Path::new(GHOSTTY) {
            return Some(process.pbsi_uid == uid);
        }
        match exe.to_str()? {
            "/usr/bin/login" if process.pbsi_uid == 0 || process.pbsi_uid == uid => {}
            "/bin/zsh" | "/bin/bash" | "/bin/sh" | "/bin/csh" | "/bin/tcsh" | "/bin/ksh"
                if process.pbsi_uid == uid => {}
            // This includes sshd, another tmux level, and custom relays.
            _ => return Some(false),
        }
        parent = process.pbsi_ppid;
    }
    Some(false)
}

fn process_info<T>(pid: libc::pid_t, flavor: libc::c_int) -> Option<T> {
    let mut info = MaybeUninit::<T>::uninit();
    let size = size_of::<T>().try_into().ok()?;
    // SAFETY: each call uses the struct associated with the requested kernel
    // flavor. Its uninitialized output buffer has enough space for that struct.
    let written = unsafe { libc::proc_pidinfo(pid, flavor, 0, info.as_mut_ptr().cast(), size) };
    if written != size {
        return None;
    }
    // SAFETY: a complete kernel result initializes the entire record.
    Some(unsafe { info.assume_init() })
}

fn executable(pid: libc::pid_t) -> Option<PathBuf> {
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: proc_pidpath gets an output buffer with its advertised maximum size.
    let result = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    if result <= 0 {
        return None;
    }
    let nul = path.iter().position(|&byte| byte == 0)?;
    let path = PathBuf::from(OsStr::from_bytes(&path[..nul]));
    path.is_absolute().then_some(path)
}
