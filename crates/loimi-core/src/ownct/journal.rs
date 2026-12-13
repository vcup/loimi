//! Proof of ownership for classic TC filters, which outlive their loader.
//! Keep this separate from the service's systemd RuntimeDirectory: systemd
//! may delete that directory between a failed service and its replacement.
use crate::lan::netns::{NetnsProbe, ProcNetns};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

const ROOT: &str = "/run/loimi-ownct";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Program {
    pub id: u32,
    pub tag: [u8; 8],
    pub loaded_ns: u64,
}

// Retain just the program currently observed in each slot and the proposed
// replacement. An interrupted atomic rename leaves either the previous journal
// or the staged journal; neither outcome can leave a successful attach unrecorded.
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record([[Option<Program>; 2]; 2]);

impl Record {
    pub fn contains(&self, point: u32, program: Program) -> bool {
        self.0[(point - 1) as usize].contains(&Some(program))
    }

    pub fn stage(&mut self, point: u32, current: Option<Program>, next: Option<Program>) {
        self.0[(point - 1) as usize] = [current, next];
    }
}

pub(super) struct Slot {
    stem: PathBuf,
    _lock: File,
}

fn secure_file(path: &Path, writable: bool, create: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(writable)
        .create(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != 0 || meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
        return Err(io::Error::other(format!(
            "unsafe ownct file {}",
            path.display()
        )));
    }
    Ok(file)
}

impl Slot {
    pub fn scope() -> io::Result<String> {
        let ns = ProcNetns::system().identity().map_err(io::Error::other)?;
        Ok(format!(
            "v1-{}-{}-{}",
            ns.boot_id(),
            ns.netns_id(),
            ns.cookie(),
        ))
    }

    pub fn lock((scope, index, v6): &(String, i32, bool)) -> io::Result<Self> {
        let stem = Path::new(ROOT).join(format!("{scope}-{index}-{}", if *v6 { 6 } else { 4 }));
        // Small initramfs deployments may not have a runtime directory yet.
        match DirBuilder::new().mode(0o755).create("/run") {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let runtime = fs::symlink_metadata("/run")?;
        if !runtime.is_dir() || runtime.uid() != 0 || runtime.mode() & 0o022 != 0 {
            return Err(io::Error::other("unsafe /run directory"));
        }
        match DirBuilder::new().mode(0o700).create(ROOT) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let meta = fs::symlink_metadata(ROOT)?;
        if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o077 != 0 {
            return Err(io::Error::other("unsafe /run/loimi-ownct directory"));
        }
        let lock = secure_file(&stem.with_extension("lock"), true, true)?;
        // Keep this lock until both directions are gone or the process dies.
        // Never unlink it, which could let two processes lock different inodes.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
            let error = io::Error::last_os_error();
            return Err(if error.kind() == io::ErrorKind::WouldBlock {
                io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "ownct pair locked by another process",
                )
            } else {
                error
            });
        }
        Ok(Self { stem, _lock: lock })
    }

    pub fn read(&self) -> io::Result<Record> {
        let file = match secure_file(&self.stem.with_extension("json"), false, false) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Record::default()),
            other => other?,
        };
        let mut bytes = Vec::new();
        file.take(4097).read_to_end(&mut bytes)?;
        if bytes.len() > 4096 {
            return Err(io::Error::other("oversized ownct journal"));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub fn write(&self, record: &Record) -> io::Result<()> {
        let tmp = self.stem.with_extension("new");
        let mut file = secure_file(&tmp, true, true)?;
        file.set_len(0)?;
        file.write_all(&serde_json::to_vec(record)?)?;
        // Publication must precede the TC mutation. No disk durability is
        // needed: the journal and its kernel objects only matter in this boot.
        fs::rename(tmp, self.stem.with_extension("json"))
    }

    pub fn clear(&self) -> io::Result<()> {
        for extension in ["new", "json"] {
            match fs::remove_file(self.stem.with_extension(extension)) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}
