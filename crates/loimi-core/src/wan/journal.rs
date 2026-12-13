//! A boot- and namespace-scoped claim on the single static main default.
use super::{Error, Route, WanPlan, error};
use crate::lan::netns::{NetnsProbe, ProcNetns};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    net::Ipv4Addr,
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

const ROOT: &str = "/run/loimi-static-wan";
// Protocol alone does not establish ownership. The random metric in the
// private claim distinguishes this addition from conventional static routes.
pub(super) const PROTOCOL: &str = "242";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Claim {
    interface: String,
    index: u32,
    gateway: Ipv4Addr,
    pub(super) metric: u32,
}

impl Claim {
    pub(super) fn new(plan: &WanPlan, index: u32, metric: u32) -> Self {
        Self {
            interface: plan.interface.clone(),
            index,
            gateway: plan.gateway,
            metric,
        }
    }

    pub(super) fn matches(&self, plan: &WanPlan, index: u32, route: &Route) -> bool {
        self.interface == plan.interface
            && self.index == index
            && self.gateway == plan.gateway
            && self.metric >= (1 << 31)
            && plan.matches(route)
            && route.protocol.as_deref() == Some(PROTOCOL)
            && route.metric == Some(self.metric)
    }
}

fn io_error(e: io::Error) -> Error {
    error(format!("static WAN route ownership: {e}"))
}

#[derive(Debug)]
pub(super) struct Journal {
    stem: PathBuf,
    pub(super) lock: File,
}

fn directory(path: &Path, mode: u32, forbidden: u32) -> io::Result<()> {
    match DirBuilder::new().mode(mode).create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != 0 || meta.mode() & forbidden != 0 {
        return Err(io::Error::other(format!("unsafe {}", path.display())));
    }
    Ok(())
}

fn file(path: &Path, create: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(create)
        .create(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != 0 || meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
        return Err(io::Error::other(format!("unsafe {}", path.display())));
    }
    Ok(file)
}

impl Journal {
    pub(super) fn open() -> Result<Self, Error> {
        let ns = ProcNetns::system().identity()?;
        directory(Path::new("/run"), 0o755, 0o022).map_err(io_error)?;
        directory(Path::new(ROOT), 0o700, 0o077).map_err(io_error)?;
        let stem = Path::new(ROOT).join(format!(
            "v1-{}-{}-{}",
            ns.boot_id(),
            ns.netns_id(),
            ns.cookie()
        ));
        // Do not unlink this inode while any cooperating process may hold it.
        let lock = file(&stem.with_extension("lock"), true).map_err(io_error)?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
            return Err(io_error(io::Error::last_os_error()));
        }
        Ok(Self { stem, lock })
    }

    pub(super) fn read(&self) -> Result<Option<Claim>, Error> {
        let file = match file(&self.stem.with_extension("json"), false) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            result => result.map_err(io_error)?,
        };
        let mut bytes = Vec::new();
        file.take(1025).read_to_end(&mut bytes).map_err(io_error)?;
        if bytes.len() > 1024 {
            return Err(error("oversized static WAN route ownership record"));
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| error(format!("invalid static WAN route ownership record: {e}")))
    }

    pub(super) fn stage(&self, claim: &Claim) -> Result<(), Error> {
        let temp = self.stem.with_extension("new");
        let mut file = file(&temp, true).map_err(io_error)?;
        file.set_len(0).map_err(io_error)?;
        serde_json::to_writer(&mut file, claim)
            .map_err(|e| error(format!("write static WAN route ownership: {e}")))?;
        file.flush().map_err(io_error)?;
        // The journal and routes only survive within the same boot. Atomic
        // publication before RTM_NEWROUTE covers a crash on either side of add.
        fs::rename(temp, self.stem.with_extension("json")).map_err(io_error)
    }

    pub(super) fn clear(&self) -> Result<(), Error> {
        for ext in ["new", "json"] {
            match fs::remove_file(self.stem.with_extension(ext)) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(io_error(e)),
            }
        }
        Ok(())
    }
}

pub(super) fn metric() -> Result<u32, Error> {
    let mut bytes = [0; 4];
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(io_error)?;
    Ok(u32::from_ne_bytes(bytes) | (1 << 31))
}
