use super::{Error, MARKER, Shell};
use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub(super) fn install(shell: Shell, script: &[u8]) -> Result<String, Error> {
    let path = destination(shell, |key| env::var_os(key))?;
    let name = path
        .to_str()
        .filter(|name| !name.contains(char::is_control))
        .ok_or_else(|| Error::new("completion", "expected a printable UTF-8 installation path"))?;
    publish(&path, script).map_err(|e| Error::new("completion", format!("{name}: {e}")))?;
    let next = match shell {
        Shell::Bash => format!(
            "Bash loads this with bash-completion. To enable now or without it, run:\n  source '{}'",
            name.replace('\'', "'\\''")
        ),
        Shell::Zsh => format!(
            "Run this after compinit and add it to .zshrc for future sessions:\n  source '{}'",
            name.replace('\'', "'\\''")
        ),
        Shell::Fish => "Fish discovers it automatically in a new session.".into(),
        Shell::Powershell => format!(
            "Run this now and add it to $PROFILE for future sessions:\n  . '{}'",
            powershell_quote(name)
        ),
        Shell::Elvish => {
            "Run this now and add it to elvish/rc.elv for future sessions:\n  use loimi".into()
        }
        Shell::Nushell => "Restart Nu to load the script from the user autoload directory.".into(),
    };
    Ok(format!("Installed {name}\n{next}"))
}

// PowerShell accepts typographic quotes as string delimiters too.
fn powershell_quote(name: &str) -> String {
    let mut quoted = String::new();
    for c in name.chars() {
        if matches!(c, '\'' | '‘' | '’' | '‚' | '‛') {
            quoted.push('\'');
        }
        quoted.push(c);
    }
    quoted
}

fn destination(shell: Shell, get: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf, Error> {
    let data = ("XDG_DATA_HOME", ".local/share");
    let config = ("XDG_CONFIG_HOME", ".config");
    let ((key, default), file) = match shell {
        Shell::Bash => {
            if let Some(dirs) = get("BASH_COMPLETION_USER_DIR")
                && let Some(dir) = env::split_paths(&dirs).find(|p| p.is_absolute())
            {
                return Ok(dir.join("completions/loimi"));
            }
            (data, "bash-completion/completions/loimi")
        }
        Shell::Zsh => (data, "zsh/site-functions/_loimi"),
        Shell::Fish => (config, "fish/completions/loimi.fish"),
        Shell::Powershell => (data, "loimi/completions/loimi.ps1"),
        Shell::Elvish => (config, "elvish/lib/loimi.elv"),
        Shell::Nushell => (config, "nushell/autoload/loimi.nu"),
    };
    let absolute = |key| get(key).map(PathBuf::from).filter(|p| p.is_absolute());
    let base = absolute(key)
        .or_else(|| absolute("HOME").map(|home| home.join(default)))
        .ok_or_else(|| {
            Error::new(
                "completion",
                format!("set {key} or HOME to an absolute path"),
            )
        })?;
    Ok(base.join(file))
}

// Only replace our own scripts. Never truncate an existing file or follow a
// link at the target, even if an initialization races another installer.
fn publish(path: &Path, script: &[u8]) -> io::Result<()> {
    let parent = path.parent().expect("completion has a parent directory");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    let directory = fs::symlink_metadata(parent)?;
    if !directory.is_dir()
        || directory.uid() != fs::metadata("/proc/self")?.uid()
        || directory.mode() & 0o022 != 0
    {
        return Err(io::Error::other(
            "expected a directory you own that is not writable by group or others",
        ));
    }
    let replacing = match File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => {
            let metadata = file.metadata()?;
            if !metadata.is_file()
                || metadata.uid() != directory.uid()
                || metadata.mode() & 0o022 != 0
            {
                return Err(io::Error::other(
                    "expected a regular file writable only by its owner",
                ));
            }
            let mut current = Vec::new();
            file.take(1024 * 1024).read_to_end(&mut current)?;
            if current == script {
                return Ok(());
            }
            if !current.ends_with(MARKER) {
                return Err(io::Error::other(
                    "move the existing file before installing Loimi completions",
                ));
            }
            true
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(script)?;
    file.as_file().sync_all()?;
    if replacing {
        file.persist(path)
    } else {
        file.persist_noclobber(path)
    }
    .map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn user_directories_respect_xdg_and_never_use_the_working_directory() {
        let paths = |key: &str| match key {
            "XDG_DATA_HOME" => Some("/data".into()),
            "XDG_CONFIG_HOME" => Some("/config".into()),
            _ => None,
        };
        for (shell, path) in [
            (Shell::Bash, "/data/bash-completion/completions/loimi"),
            (Shell::Zsh, "/data/zsh/site-functions/_loimi"),
            (Shell::Fish, "/config/fish/completions/loimi.fish"),
            (Shell::Powershell, "/data/loimi/completions/loimi.ps1"),
            (Shell::Elvish, "/config/elvish/lib/loimi.elv"),
            (Shell::Nushell, "/config/nushell/autoload/loimi.nu"),
        ] {
            assert_eq!(destination(shell, paths).unwrap(), Path::new(path));
            assert!(destination(shell, |_| Some("relative".into())).is_err());
        }
        let home = |k: &str| Some(if k == "HOME" { "/home/me" } else { "" }.into());
        assert_eq!(
            destination(Shell::Fish, home).unwrap(),
            Path::new("/home/me/.config/fish/completions/loimi.fish")
        );
        assert_eq!(
            destination(Shell::Bash, home).unwrap(),
            Path::new("/home/me/.local/share/bash-completion/completions/loimi")
        );
        assert_eq!(
            destination(Shell::Bash, |_| Some("/custom:/fallback".into())).unwrap(),
            Path::new("/custom/completions/loimi")
        );
    }

    #[test]
    fn repeated_install_is_a_noop_and_managed_updates_are_atomic() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("site-functions/_loimi");
        let script = super::super::script(Shell::Zsh).unwrap();
        assert!(script.starts_with(b"#compdef loimi\n"));
        publish(&path, &script).unwrap();
        let first = fs::metadata(&path).unwrap();
        assert_eq!(first.mode() & 0o777, 0o600);
        publish(&path, &script).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().ino(), first.ino());
        let revised = [b"# updated\n".as_slice(), MARKER].concat();
        publish(&path, &revised).unwrap();
        assert_ne!(fs::metadata(&path).unwrap().ino(), first.ino());
        assert_eq!(fs::read(&path).unwrap(), revised);
    }

    #[test]
    fn reject_foreign_files_links_and_shared_directories() {
        let home = tempfile::tempdir().unwrap();
        let original = home.path().join("custom");
        let link = home.path().join("link");
        fs::write(&original, "user script").unwrap();
        symlink(&original, &link).unwrap();
        assert!(publish(&original, MARKER).is_err());
        assert!(publish(&link, MARKER).is_err());
        assert!(link.is_symlink());
        assert_eq!(fs::read_to_string(&original).unwrap(), "user script");
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o770)).unwrap();
        let new_file = home.path().join("new");
        assert!(publish(&new_file, MARKER).is_err());
        assert!(!new_file.exists());
    }
}
