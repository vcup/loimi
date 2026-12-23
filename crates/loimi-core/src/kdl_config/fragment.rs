use super::{Config, Error, KdlDocument};
use crate::config::ConfigWarning;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    io::Read,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

const MAX_FILES: usize = 32;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_FRAGMENT: usize = 1024 * 1024;

fn invalid() -> Error {
    Error::new(
        "config_read",
        "unsafe, unreadable or oversized local configuration file",
    )
}

fn read_file(directory: &File, name: &std::ffi::OsStr, limit: usize) -> Result<String, Error> {
    let path = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd())).join(name);
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .map_err(|_| invalid())?;
    let meta = file.metadata().map_err(|_| invalid())?;
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.nlink() != 1
        || meta.mode() & 0o022 != 0
        || meta.len() > limit as u64
    {
        return Err(invalid());
    }
    let mut text = String::new();
    file.take(limit as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| invalid())?;
    if text.len() > limit {
        return Err(invalid());
    }
    Ok(text)
}

/// Non-fatal observations about the main configuration file itself.
///
/// The main file carries the management token and may carry PPPoE credentials,
/// so its ownership and mode are reported by `config check` and logged at load
/// time. They never refuse the file: a deployment that is mid-migration or a
/// container whose uid mapping differs must still start and report its state.
/// Include fragments are *not* described here: [`read_file`] already refuses an
/// include that is not owned by this user, linked, or group/other writable.
pub(crate) fn permission_warnings(path: &Path) -> Vec<ConfigWarning> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Vec::new();
    };
    if !meta.is_file() {
        return Vec::new();
    }
    let mut warnings = Vec::new();
    let euid = unsafe { libc::geteuid() };
    if meta.uid() != euid && meta.uid() != 0 {
        warnings.push(ConfigWarning::new(
            "config_owner",
            format!(
                "{} is owned by uid {}, not by this user (uid {euid}) or root; confirm the \
                 service reads the file you intend and that the owner may not change the \
                 management token",
                path.display(),
                meta.uid()
            ),
        ));
    }
    let mode = meta.mode() & 0o777;
    if mode & 0o022 != 0 {
        warnings.push(ConfigWarning::new(
            "config_permissions",
            format!(
                "{} has mode {mode:04o}: group or other can write it; the management token and \
                 any PPPoE credentials must not be writable by another account. Use 0600",
                path.display()
            ),
        ));
    } else if mode & 0o044 != 0 {
        warnings.push(ConfigWarning::new(
            "config_permissions",
            format!(
                "{} has mode {mode:04o}: group or other can read the management token (and any \
                 PPPoE credentials) in it; use 0600",
                path.display()
            ),
        ));
    }
    warnings
}

/// Load the main configuration without semantic validation. The subscription
/// store merge needs this: a rule in the main file may name a
/// `group:<subscription>` that only the store supplies, so validating the main
/// file on its own would reject a configuration that is valid once merged.
/// [`Config::load`] merges the store and validates the result.
pub(crate) fn load_path_unvalidated(path: &Path) -> Result<Config, Error> {
    let original = std::fs::read_to_string(path)
        .map_err(|error| Error::new("config_read", format!("{}: {error}", path.display())))?;
    let doc = Config::parse_document(&original)?;
    let includes = doc
        .nodes()
        .iter()
        .filter(|n| n.name().value() == "proxy")
        .filter_map(|n| n.children())
        .any(|body| body.nodes().iter().any(|n| n.name().value() == "include"));
    if !includes {
        return Config::decode_document_with(&original, &doc, false);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(parent)
        .map_err(|_| invalid())?;
    let text = read_file(&directory, path.file_name().ok_or_else(invalid)?, MAX_BYTES)?;
    if text != original {
        return Err(invalid());
    }
    Ok(expand(&text, &directory, doc, false)?.0)
}

fn record(hash: &mut Sha256, path: &str, text: &str) {
    for part in [path, text] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
}

pub(crate) fn load_local(text: &str, directory: &File) -> Result<(Config, String, bool), Error> {
    expand(text, directory, Config::parse_document(text)?, true)
}

pub(crate) fn load_local_unvalidated(
    text: &str,
    directory: &File,
) -> Result<(Config, String, bool), Error> {
    expand(text, directory, Config::parse_document(text)?, false)
}

fn expand(
    text: &str,
    directory: &File,
    mut doc: KdlDocument,
    validate: bool,
) -> Result<(Config, String, bool), Error> {
    let mut remaining = MAX_BYTES;
    let mut paths = HashSet::new();
    let mut hash = Sha256::new();
    for proxy in doc
        .nodes_mut()
        .iter_mut()
        .filter(|n| n.name().value() == "proxy")
    {
        let Some(body) = proxy.children_mut().as_mut() else {
            continue;
        };
        for node in std::mem::take(body.nodes_mut()) {
            if node.name().value() != "include" {
                body.nodes_mut().push(node);
                continue;
            }
            let [entry] = node.entries() else {
                return Err(invalid());
            };
            let name = entry.value().as_string().ok_or_else(invalid)?;
            if node.ty().is_some()
                || node.children().is_some()
                || entry.ty().is_some()
                || entry.name().is_some()
                || !name.ends_with(".kdl")
                || name.contains(['/', '\\', ':'])
                || name.chars().any(char::is_control)
                || paths.len() >= MAX_FILES
                || !paths.insert(name.to_owned())
            {
                return Err(invalid());
            }
            if paths.len() == 1 {
                remaining = remaining.checked_sub(text.len()).ok_or_else(invalid)?;
                record(&mut hash, "", text);
            }
            let fragment = read_file(directory, name.as_ref(), remaining.min(MAX_FRAGMENT))?;
            remaining -= fragment.len();
            record(&mut hash, name, &fragment);
            // Append directly: included nodes never pass through the expander.
            let mut parsed = KdlDocument::parse_v2(&fragment)
                .map_err(|_| Error::new("config_parse", "invalid proxy fragment syntax"))?;
            body.nodes_mut().append(parsed.nodes_mut());
        }
    }
    // With includes the merged document may still fail semantic validation:
    // `Config::load` validates only after merging the subscription store, and a
    // rule may name a `group:<subscription>` the store supplies. Structural
    // errors stay `config_parse`; validation errors surface from the caller.
    let config = Config::decode_document_with(text, &doc, validate);
    if paths.is_empty() {
        return Ok((config?, format!("{:x}", Sha256::digest(text)), false));
    }
    let config = config
        .map_err(|_| Error::new("config_parse", "invalid configuration after proxy includes"))?;
    Ok((config, format!("{:x}", hash.finalize()), true))
}
