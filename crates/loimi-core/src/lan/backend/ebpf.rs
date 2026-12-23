//! WAN tc NAT shares the forwarding and reverse-path ownership records.
use super::{
    Error, Forwarding, ForwardingObservation, LanPlan, NAT_UNAVAILABLE, NatAvailability,
    NatController, NatStatus,
};
use crate::ownct;
use std::{io, net::Ipv4Addr, os::fd::AsRawFd, sync::Arc};

type Order = Box<dyn Fn() -> Result<crate::config::TcxOrder, Error> + Send + Sync>;
type ProbeFn = Arc<dyn Fn(&str) -> ownct::Probe + Send + Sync>;

pub(super) struct Backend {
    order: Order,
    base: Forwarding,
    wans: Vec<(String, Option<Ipv4Addr>)>,
    /// Zero-side-effect capability probe, one call per WAN. The default is
    /// [`ownct::probe`]; tests inject a verdict so no BPF permission is needed.
    probe: ProbeFn,
}

fn failure(message: impl std::fmt::Display) -> Error {
    Error::new("lan_nat", format!("ownct: {message}")).with_kind("nat_ebpf")
}

fn primary_ipv4(wan: &str) -> io::Result<Ipv4Addr> {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    // SAFETY: ifreq contains only plain data. Leave room for the terminating NUL.
    let mut req: libc::ifreq = unsafe { std::mem::zeroed() };
    if wan.len() >= req.ifr_name.len() || wan.as_bytes().contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for (dst, src) in req.ifr_name.iter_mut().zip(wan.bytes()) {
        *dst = src as libc::c_char;
    }
    // SAFETY: a successful SIOCGIFADDR on this IPv4 socket populates sockaddr_in.
    unsafe {
        if libc::ioctl(socket.as_raw_fd(), libc::SIOCGIFADDR, &mut req) < 0 {
            return Err(io::Error::last_os_error());
        }
        let addr = std::ptr::addr_of!(req.ifr_ifru.ifru_addr)
            .cast::<libc::sockaddr_in>()
            .read_unaligned();
        Ok(Ipv4Addr::from(addr.sin_addr.s_addr.to_ne_bytes()))
    }
}

impl Backend {
    pub(super) fn new(plan: &LanPlan, order: Order) -> Result<Self, Error> {
        let mut wans = plan.nat_wans.clone();
        if wans.is_empty() {
            let [wan] = plan.wan_interfaces() else {
                return Err(failure("configure wan.interface or one lan.wan-interface"));
            };
            wans.push((wan.clone(), None));
        }
        if wans.iter().any(|(wan, _)| wan == plan.interface()) || !plan.masquerade() {
            return Err(failure("requires a distinct WAN and masquerade=true"));
        }
        Ok(Self {
            order,
            base: Forwarding::new(&plan.forwarding_only()),
            wans,
            probe: Arc::new(ownct::probe),
        })
    }
    fn ours(&self) -> bool {
        matches!(
            self.base.forwarding.observe(),
            ForwardingObservation::Ours(_)
        )
    }
    /// The readback capability gap, if any WAN reports one. A missing interface
    /// or an empty chain is not a gap; only a refused `BPF_PROG_QUERY` is.
    fn probe_gap(&self) -> Option<&'static str> {
        self.wans
            .iter()
            .find_map(|(wan, _)| match (self.probe)(wan) {
                ownct::Probe::Denied => Some(ownct::READBACK_DENIED),
                ownct::Probe::Ready | ownct::Probe::Absent => None,
            })
    }
}

impl NatController for Backend {
    fn availability(&self) -> NatAvailability {
        match self.probe_gap() {
            Some(why) => NatAvailability::Unavailable { why },
            None => NatAvailability::Available,
        }
    }
    fn capability_refusal(&self) -> Option<Error> {
        self.base.capability_refusal()
    }
    fn forwarding_restore_pending(&self) -> bool {
        self.base.forwarding_restore_pending()
    }
    fn source_validation_restore_pending(&self) -> bool {
        self.base.source_validation_restore_pending()
    }
    fn status(&self) -> NatStatus {
        let mut status = self.base.status();
        status.owned = false;
        // A capability gap with nothing registered is `已停用`, never `需恢复`:
        // nothing was attempted and no resource of ours is left behind. A
        // registry that still names a pair is the exception — a refused query
        // cannot prove absence, so that stays recovery rather than a clean stop.
        if let Some(why) = self.probe_gap() {
            if ownct::holds_attachments() {
                // A refused query cannot prove absence: a registry that still
                // names a live pair is residual ownership, never a clean stop.
                status.state = "需恢复";
                status.reason = format!("ownct_readback: {why}; attachments still registered");
            } else if status.state == "需恢复" {
                // The base observation already names a namespace debt this
                // backend cannot clear (a foreign or unreadable forwarding
                // record). A capability gap on top of it is still a recovery,
                // not a clean stop.
                status.reason = format!("ownct_readback: {why}; {}", status.reason);
            } else {
                status.state = "已停用";
                status.reason = format!("{NAT_UNAVAILABLE}: ownct readback unavailable ({why})");
            }
            return status;
        }
        let count = self.wans.iter().try_fold(0usize, |n, (wan, _)| {
            ownct::installed(wan).map(|ok| n + usize::from(ok))
        });
        match count {
            Ok(n) if n == self.wans.len() => {
                status.owned = self.ours();
                if status.owned && status.state == "运行中" {
                    status.reason = format!(
                        "ownct_active: {}",
                        self.wans
                            .iter()
                            .map(|(w, _)| w.as_str())
                            .collect::<Vec<_>>()
                            .join(",")
                    );
                } else if status.state == "已停用"
                    && (status.restore_pending || status.source_validation_restore_pending)
                {
                    // P0-5: ownct is installed, but the base reports an unprovable
                    // forwarding/source record as pending and owns no forwarding
                    // baseline. The attachments are this slice's own and do not
                    // become 需恢复 just because the forwarding half is degraded;
                    // the pending report stays in the reason and in the flags.
                    status.reason = format!("ownct_present: {}", status.reason);
                } else {
                    status.state = "需恢复";
                    status.reason = format!("ownct_present: {}", status.reason);
                }
            }
            Ok(n) if n != 0 || status.state == "运行中" => {
                status.state = "需恢复";
                status.reason = "ownct_missing".into();
            }
            Err(e) => {
                status.state = "需恢复";
                status.reason = format!("ownct_readback: {e}");
            }
            _ => {}
        }
        status
    }
    fn apply(&self) -> Result<NatStatus, Error> {
        // The service refuses a capability gap before `apply`; a direct caller
        // gets the same named refusal instead of a mid-write `nat_ebpf` failure.
        if let Some(why) = self.probe_gap() {
            return Err(
                Error::new("lan_nat", format!("ownct readback unavailable: {why}"))
                    .with_kind(NAT_UNAVAILABLE),
            );
        }
        let mut targets = Vec::new();
        for (wan, expected) in &self.wans {
            let public = primary_ipv4(wan).map_err(|e| failure(format!("{wan} IPv4: {e}")))?;
            if expected.is_some_and(|ip| ip != public)
                || targets.iter().any(|(_, ip)| *ip == public)
            {
                return Err(failure(format!(
                    "{wan}: unexpected or duplicate public IPv4 {public}"
                )));
            }
            if ownct::installed(wan).map_err(failure)? && !self.ours() {
                return Err(failure("existing hooks without matching forwarding owner"));
            }
            targets.push((wan, public));
        }
        let plan = &self.base.plan;
        let order = (self.order)()?;
        let result = (|| {
            for (wan, public) in targets {
                ownct::install(wan, plan.pool().network(), plan.prefixlen(), public, order)
                    .map_err(failure)?;
            }
            for (wan, _) in &self.wans {
                if !ownct::installed(wan).map_err(failure)? {
                    return Err(failure(format!("{wan}: incomplete tc pair")));
                }
            }
            self.base.apply()?;
            let status = self.status();
            // An unprovable forwarding/source-validation record is reported as
            // pending, never adopted: the base cannot write `ip_forward` to 1
            // without a baseline, so the NAT half stays 已停用/owned=false. That
            // is a named degradation, not a failed start (P0-5): ownct was
            // installed and is left in place for a retry/cleanup. Only a real
            // ownership/readback failure (运行中 mismatch or 需恢复) is an error.
            if status.owned && status.state == "运行中" {
                Ok(status)
            } else if status.state == "已停用"
                && (status.restore_pending || status.source_validation_restore_pending)
            {
                Ok(status)
            } else {
                Err(failure(status.reason))
            }
        })();
        result.map_err(|e| match self.remove() {
            Ok(_) => e,
            Err(cleanup) => failure(format!("{e}; cleanup: {cleanup}")),
        })
    }
    fn remove(&self) -> Result<NatStatus, Error> {
        let release = self.base.remove();
        if release.is_err() && self.base.forwarding_restore_pending() {
            return release;
        }
        let mut errors = Vec::new();
        if let Err(e) = release {
            errors.push(e.to_string());
        }
        for (wan, _) in self.wans.iter().rev() {
            if let Err(e) = ownct::remove(wan) {
                errors.push(format!("{wan}: {e}"));
            }
        }
        if !errors.is_empty() {
            return Err(failure(errors.join("; ")));
        }
        Ok(self.status())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lan::{LanPlan, ProcSysctl};

    /// A masquerade plan whose namespace record and sysctl live in a temp dir.
    ///
    /// No `wan-interface` is named, so `source_validation` resolves to `off`
    /// and no test reads the host's `rp_filter`.
    fn fixture() -> (tempfile::TempDir, LanPlan) {
        let dir = tempfile::tempdir().unwrap();
        let lease = dir.path().join("leases.toml");
        let state = dir.path().join("forwarding.toml");
        let config = crate::config::Config::parse(&format!(
            r#"
schema 1
management {{ listen "127.0.0.1:8080"; token "0123456789abcdef0123456789abcdef" }}
dns {{ upstream "192.0.2.53:53" }}
wan {{ interface "wan0"; address "192.0.2.2/24"; gateway "192.0.2.1"; }}
lan {{
    enabled #true
    interface "eth1"
    address "10.14.0.1/24"
    pool-start "10.14.0.100"
    pool-end "10.14.0.110"
    lease-path "{}"
    forwarding-state-path "{}"
    masquerade #true
}}
"#,
            lease.display(),
            state.display()
        ))
        .unwrap();
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        assert!(plan.masquerade());
        assert_eq!(plan.nat_wans.len(), 1);
        (dir, plan)
    }

    fn backend(dir: &tempfile::TempDir, plan: &LanPlan, probe: ProbeFn) -> Backend {
        let proc_root = dir.path().join("proc/net/ipv4");
        std::fs::create_dir_all(&proc_root).unwrap();
        std::fs::write(proc_root.join("ip_forward"), "0\n").unwrap();
        Backend {
            order: Box::new(|| Ok(crate::config::TcxOrder::Last)),
            base: Forwarding::with_sysctl(
                &plan.forwarding_only(),
                Arc::new(ProcSysctl::new(proc_root)),
            ),
            wans: plan.nat_wans.clone(),
            probe,
        }
    }

    fn fixed(probe: ownct::Probe) -> ProbeFn {
        Arc::new(move |_| probe)
    }

    #[test]
    fn a_refused_readback_is_a_named_capability_gap_not_a_damaged_slice() {
        let (dir, plan) = fixture();
        let backend = backend(&dir, &plan, fixed(ownct::Probe::Denied));
        assert_eq!(
            backend.availability(),
            NatAvailability::Unavailable {
                why: ownct::READBACK_DENIED
            }
        );
        let status = backend.status();
        assert_eq!(status.state, "已停用", "a capability gap is not damage");
        assert!(!status.owned);
        assert!(
            status.reason.starts_with("nat_unavailable:"),
            "{}",
            status.reason
        );
        assert!(
            status.reason.contains(ownct::READBACK_DENIED),
            "{}",
            status.reason
        );
        assert!(!status.reason.contains("ownct_present"));
        assert!(!status.reason.contains("ownct_readback:"));
        // The plan still reports what it can observe without writing.
        assert_eq!(status.forwarding.as_deref(), Some("0"));

        // `apply` refuses by name before any write, for a direct caller.
        let error = backend.apply().unwrap_err();
        assert_eq!(error.kind(), Some(crate::lan::NAT_UNAVAILABLE), "{error}");
        assert!(error.message().contains(ownct::READBACK_DENIED), "{error}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("proc/net/ipv4/ip_forward"))
                .unwrap()
                .trim(),
            "0"
        );
        assert!(
            !plan.forwarding_state_path().exists(),
            "no record was written"
        );
    }

    #[test]
    fn an_absent_or_empty_wan_is_not_a_capability_gap() {
        let (dir, plan) = fixture();
        // A PPP WAN that is not up yet has no interface and no chain: that is a
        // fact the write path names, never a reason to report a missing capability.
        for probe in [ownct::Probe::Absent, ownct::Probe::Ready] {
            let backend = backend(&dir, &plan, fixed(probe));
            assert_eq!(backend.availability(), NatAvailability::Available);
        }
    }

    #[test]
    fn one_refused_wan_out_of_several_is_still_a_gap() {
        let (dir, plan) = fixture();
        let probe: ProbeFn = Arc::new(|wan| {
            if wan == "wan0" {
                ownct::Probe::Ready
            } else {
                ownct::Probe::Denied
            }
        });
        let mut backend = backend(&dir, &plan, probe);
        backend.wans.push(("wan1".into(), None));
        assert_eq!(
            backend.availability(),
            NatAvailability::Unavailable {
                why: ownct::READBACK_DENIED
            }
        );
    }

    #[test]
    fn a_capability_gap_does_not_mask_a_namespace_recovery_debt() {
        let (dir, plan) = fixture();
        let backend = backend(&dir, &plan, fixed(ownct::Probe::Denied));
        // Make the base observation unreadable: `ip_forward` cannot be read, so
        // the base already reports `需恢复`. A refused probe must not downgrade
        // that to a clean `已停用`.
        std::fs::remove_file(dir.path().join("proc/net/ipv4/ip_forward")).unwrap();
        let status = backend.status();
        assert_eq!(status.state, "需恢复", "{}", status.reason);
        assert!(
            status.reason.starts_with("ownct_readback:"),
            "{}",
            status.reason
        );
        assert!(
            status.reason.contains(ownct::READBACK_DENIED),
            "{}",
            status.reason
        );
        assert!(!status.owned);
    }
}
