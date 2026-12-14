//! WAN tc NAT shares the forwarding and reverse-path ownership records.
use super::{
    Error, Forwarding, ForwardingObservation, LanPlan, NatAvailability, NatController, NatStatus,
};
use crate::ownct;
use std::{io, net::Ipv4Addr, os::fd::AsRawFd};

type Order = Box<dyn Fn() -> Result<crate::config::TcxOrder, Error> + Send + Sync>;

pub(super) struct Backend {
    order: Order,
    base: Forwarding,
    wans: Vec<(String, Option<Ipv4Addr>)>,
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
                return Err(failure(
                    "configure [wan].interface or one lan.wan_interface",
                ));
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
        })
    }
    fn ours(&self) -> bool {
        matches!(
            self.base.forwarding.observe(),
            ForwardingObservation::Ours(_)
        )
    }
}

impl NatController for Backend {
    fn availability(&self) -> NatAvailability {
        NatAvailability::Available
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
            if status.owned && status.state == "运行中" {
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
