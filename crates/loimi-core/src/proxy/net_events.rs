//! Coalesce rtnetlink notifications into a request to recheck live kernel state.
use std::io;

pub(super) struct NetEvents(socket2::Socket);

impl NetEvents {
    pub(super) fn addresses() -> io::Result<Self> {
        Self::watch((libc::RTMGRP_IPV4_IFADDR | libc::RTMGRP_IPV6_IFADDR) as u32)
    }

    pub(super) fn routes() -> io::Result<Self> {
        // RTNLGRP_* are one-based indexes, unlike the legacy RTMGRP_* masks.
        let ipv6_rule = 1 << (libc::RTNLGRP_IPV6_RULE - 1);
        let routes = libc::RTMGRP_IPV4_ROUTE | libc::RTMGRP_IPV6_ROUTE | libc::RTMGRP_IPV4_RULE;
        Self::watch(routes as u32 | ipv6_rule)
    }

    fn watch(groups: u32) -> io::Result<Self> {
        use std::os::fd::AsRawFd;
        let events = socket2::Socket::new(
            libc::AF_NETLINK.into(),
            socket2::Type::DGRAM,
            Some(libc::NETLINK_ROUTE.into()),
        )?;
        events.set_nonblocking(true)?;
        // SAFETY: zero is valid for sockaddr_nl, including the kernel-assigned pid.
        let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        addr.nl_family = libc::AF_NETLINK as _;
        addr.nl_groups = groups;
        // SAFETY: bind reads a live sockaddr_nl of the supplied size.
        if unsafe {
            libc::bind(
                events.as_raw_fd(),
                std::ptr::from_ref(&addr).cast(),
                std::mem::size_of_val(&addr) as _,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(events))
    }

    pub(super) fn changed(&self) -> bool {
        // Datagram contents are irrelevant: even loss (ENOBUFS) demands a
        // fresh check. Bound work under churn; leave the rest for next time.
        for i in 0..32 {
            match self.0.recv(&mut [std::mem::MaybeUninit::uninit(); 1]) {
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return i != 0,
                Err(_) => return true,
            }
        }
        true
    }
}
