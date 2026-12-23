use super::{PppoeCredentials, Session, nameservers, valid_interface};
use std::{
    env, fs, io,
    net::Ipv4Addr,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
};

const PREFIX: &str = "/run/loimi-ppp-";
// pppd's defaults are system hooks (/etc/ppp/ip-down, auth-up, ...). Our
// managed session owns only ip-up/ipv6-up; every other hook points into the
// private state directory at a name that never exists, so an inherited system
// script cannot run. Options without a priority flag can still be overridden by
// /etc/ppp/options.<device>; the administrator owns that boundary.
const UNUSED_HOOKS: &[&str] = &[
    "ip-down-script",
    "ip-pre-up-script",
    "auth-up-script",
    "auth-down-script",
    "net-init-script",
    "net-pre-up-script",
    "net-down-script",
];
pub(super) struct State(PathBuf);

impl State {
    pub(super) fn configure(
        cmd: &mut Command,
        credentials: &PppoeCredentials,
        ipv6: bool,
    ) -> io::Result<Self> {
        let uuid = fs::read_to_string("/proc/sys/kernel/random/uuid")?;
        let path = PathBuf::from(format!("{PREFIX}{}", uuid.trim()));
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        let state = Self(path);
        write_credentials(&state.0, credentials)?;
        add_options(cmd, &state.0, ipv6, &env::current_exe()?);
        Ok(state)
    }
}

fn write_credentials(dir: &Path, credentials: &PppoeCredentials) -> io::Result<()> {
    use io::Write;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dir.join("credentials"))?;
    file.write_all(format!("{}\n{}\n", credentials.username, credentials.password).as_bytes())
}

fn add_options(cmd: &mut Command, dir: &Path, ipv6: bool, exe: &Path) {
    cmd.arg("+ua")
        .arg(dir.join("credentials"))
        .arg("ip-up-script")
        .arg(exe)
        .arg("ipparam")
        .arg(dir);
    for hook in UNUSED_HOOKS {
        cmd.arg(hook).arg(dir.join(format!("unused-{hook}")));
    }
    if ipv6 {
        cmd.arg("ipv6-up-script")
            .arg(exe)
            .arg("ipv6-down-script")
            .arg(dir.join("unused-ipv6-down-script"));
    }
}
impl Drop for State {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Dispatch only our private ipparam before normal CLI parsing.
pub fn weighted_hook() -> Option<io::Result<()>> {
    let args: Vec<_> = env::args_os().collect();
    let [_, interface, _, _, local, remote, param] = args.as_slice() else {
        return None;
    };
    let token = param.to_str()?.strip_prefix(PREFIX)?;
    if token.len() != 36 || !token.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return None;
    }
    let interface = interface.to_str()?;
    let local = local.to_str()?;
    let v4 = local.parse::<Ipv4Addr>().ok();
    let pair = || {
        let local = local.parse::<std::net::Ipv6Addr>().ok()?;
        let peer = remote.to_str()?.parse::<std::net::Ipv6Addr>().ok()?;
        (local.is_unicast_link_local() && peer.is_unicast_link_local() && local != peer)
            .then_some((local, peer))
    };
    let pair = pair();
    if v4.is_none() && pair.is_none() {
        return None;
    }
    if !valid_interface(interface) {
        return None;
    }
    Some((|| {
        let dir = PathBuf::from(param);
        let meta = fs::symlink_metadata(&dir)?;
        if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o777 != 0o700 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        // SAFETY: getppid takes no pointers. pppd forks the script directly.
        let pid = unsafe { libc::getppid() };
        let index = fs::read_to_string(format!("/sys/class/net/{interface}/ifindex"))?;
        let index = index.trim();
        let (name, record) = if let Some((local, peer)) = pair {
            (
                "ipv6",
                format!("{pid} {interface} {index} {local} {peer}\n"),
            )
        } else {
            let mut record = format!("{pid} {interface} {index} {}\n", v4.unwrap());
            for key in ["DNS1", "DNS2"] {
                if let Some(ip) = env::var(key).ok().and_then(|s| s.parse::<Ipv4Addr>().ok()) {
                    record.push_str(&format!("nameserver {ip}\n"));
                }
            }
            ("dns", record)
        };
        let tmp = dir.join(format!("{name}.pending"));
        fs::write(&tmp, record)?;
        fs::rename(tmp, dir.join(name))
    })())
}

impl Session {
    /// Require the owned pppd's IPv6CP hook and matching live kernel state.
    pub fn owns_ipv6_link(&self, state: &serde_json::Value) -> bool {
        let (Some(child), Some(hook), Some(index)) =
            (&self.child, &self.hook, state["ifindex"].as_u64())
        else {
            return false;
        };
        let v6 = &state["ipv6"];
        let (Some(local), Some(peer)) = (
            super::link_local(&v6["local"]),
            super::link_local(&v6["peer"]),
        ) else {
            return false;
        };
        self.ipv6
            && v6["reason"] == "negotiated"
            && local != peer
            && fs::read_to_string(hook.0.join("ipv6")).is_ok_and(|s| {
                s == format!("{} {} {index} {local} {peer}\n", child.id(), self.interface)
            })
    }

    pub fn owns_link(&self, state: &serde_json::Value) -> bool {
        self.link_dns(state).is_some()
    }

    // A completed hook with no negotiated DNS still proves link ownership.
    pub(super) fn link_dns(&self, state: &serde_json::Value) -> Option<Vec<Ipv4Addr>> {
        self.session_dns(
            state["ifindex"].as_u64()?,
            state["address"].as_str()?.parse().ok()?,
        )
    }

    pub fn session_dns(&self, ifindex: u64, address: Ipv4Addr) -> Option<Vec<Ipv4Addr>> {
        let (Some(child), Some(state)) = (&self.child, &self.hook) else {
            return None;
        };
        let expected = format!("{} {} {ifindex} {address}\n", child.id(), self.interface);
        fs::read_to_string(state.0.join("dns"))
            .ok()
            .and_then(|s| s.strip_prefix(&expected).map(nameservers))
    }
}

#[test]
fn weighted_identity_and_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session");
    fs::create_dir(&path).unwrap();
    let child = Command::new("sleep").arg("10").spawn().unwrap();
    let pid = child.id();
    let mut session = Session {
        weighted: true,
        ipv6: false,
        hook: Some(State(path.clone())),
        child: Some(child),
        stderr: None,
        interface: "ppp0".into(),
        credentials: PppoeCredentials {
            device: "eth0".into(),
            username: "user".into(),
            password: "secret".into(),
        },
        route: None,
    };
    let local = Ipv4Addr::new(192, 0, 2, 1);
    let write = |id| {
        fs::write(
            path.join("dns"),
            format!("{id} ppp0 7 {local}\nnameserver 192.0.2.53\nnameserver 192.0.2.54\n"),
        )
        .unwrap()
    };
    write(pid + 1);
    assert!(session.session_dns(7, local).is_none());
    write(pid);
    assert!(session.session_dns(8, local).is_none());
    assert!(session.session_dns(7, Ipv4Addr::LOCALHOST).is_none());
    assert_eq!(session.session_dns(7, local).unwrap().len(), 2);
    fs::write(path.join("dns"), format!("{pid} ppp0 7 {local}\n")).unwrap();
    assert_eq!(session.session_dns(7, local), Some(vec![]));
    session.stop().unwrap();
    assert!(!path.exists());
}

#[test]
fn credentials_stay_in_private_file_and_out_of_arguments() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let state = dir
        .path()
        .join("loimi-ppp-01234567-89ab-cdef-0123-456789abcdef");
    fs::DirBuilder::new().mode(0o700).create(&state).unwrap();
    let credentials = PppoeCredentials {
        device: "eth1".into(),
        username: "account@isp".into(),
        password: "p@ss \"word\" $HOME".into(),
    };
    write_credentials(&state, &credentials).unwrap();
    let file = state.join("credentials");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "account@isp\np@ss \"word\" $HOME\n"
    );
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(&state).unwrap().permissions().mode() & 0o777,
        0o700
    );

    let mut cmd = Command::new("pppd");
    add_options(&mut cmd, &state, false, Path::new("/opt/loimi"));
    let args: Vec<_> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(args.contains(&"+ua".into()));
    assert!(args.contains(&file.to_string_lossy().into_owned()));
    assert!(
        args.iter()
            .all(|a| !a.contains("p@ss") && !a.contains("account@isp"))
    );
    for hook in UNUSED_HOOKS {
        let i = args.iter().position(|a| a == hook).unwrap();
        assert_eq!(
            args[i + 1],
            state.join(format!("unused-{hook}")).to_string_lossy(),
            "{hook}"
        );
        assert!(!Path::new(&args[i + 1]).exists());
    }
    let i = args.iter().position(|a| a == "ip-up-script").unwrap();
    assert_eq!(args[i + 1], "/opt/loimi");
    let i = args.iter().position(|a| a == "ipparam").unwrap();
    assert_eq!(args[i + 1], state.to_string_lossy());

    // A second credential file in the same state directory is refused.
    assert!(write_credentials(&state, &credentials).is_err());
}
