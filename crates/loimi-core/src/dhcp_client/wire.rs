use super::*;
const COOKIE: [u8; 4] = [99, 130, 83, 99];
#[derive(Clone, Copy)]
pub(super) enum Request {
    Discover,
    Select(Ipv4Addr, Ipv4Addr),
    Renew(Ipv4Addr),
    Release(Ipv4Addr, Ipv4Addr),
}
pub(super) fn packet(mac: [u8; 6], xid: [u8; 4], request: Request) -> Vec<u8> {
    let mut p = vec![0; 240];
    p[..3].copy_from_slice(&[1, 1, 6]);
    p[4..8].copy_from_slice(&xid);
    p[28..34].copy_from_slice(&mac);
    p[236..].copy_from_slice(&COOKIE);
    let kind = match request {
        Request::Discover => 1,
        Request::Release(..) => 7,
        _ => 3,
    };
    p.extend([53, 1, kind, 61, 7, 1]);
    p.extend(mac);
    match request {
        Request::Discover | Request::Select(..) => p[10] = 128,
        Request::Renew(ip) | Request::Release(ip, _) => p[12..16].copy_from_slice(&ip.octets()),
    }
    if let Request::Select(ip, _) = request {
        p.extend([50, 4]);
        p.extend(ip.octets())
    }
    if let Request::Select(_, server) | Request::Release(_, server) = request {
        p.extend([54, 4]);
        p.extend(server.octets())
    }
    if kind != 7 {
        p.extend([55, 6, 1, 3, 6, 51, 58, 59]);
    }
    p.push(255);
    p.resize(300, 0);
    p
}
fn ip(b: &[u8]) -> Option<Ipv4Addr> {
    let a = Ipv4Addr::from(<[u8; 4]>::try_from(b).ok()?);
    ((1..224).contains(&a.octets()[0]) && !a.is_loopback() && !a.is_link_local()).then_some(a)
}
pub(super) enum Reply {
    Offer(Ipv4Addr, Ipv4Addr),
    Ack(Lease),
    Nak,
}
pub(super) fn parse(
    p: &[u8],
    mac: [u8; 6],
    xid: [u8; 4],
    request: Request,
    expected: Option<Ipv4Addr>,
) -> Option<Reply> {
    if p.len() < 241
        || p[..3] != [2, 1, 6]
        || p[4..8] != xid
        || p[28..34] != mac
        || p[236..240] != COOKIE
    {
        return None;
    }
    let mut opts = [None; 256];
    let mut tail = &p[240..];
    loop {
        let (&code, rest) = tail.split_first()?;
        tail = rest;
        match code {
            0 => continue,
            255 => break,
            _ => {
                let (&len, rest) = tail.split_first()?;
                let (data, next) = rest.split_at_checked(len as usize)?;
                tail = next;
                if opts[code as usize].replace(data).is_some() {
                    return None;
                }
            }
        }
    }
    let server = ip(opts[54]?)?;
    if expected.is_some_and(|s| s != server) {
        return None;
    }
    let kind = opts[53]?;
    if matches!(request, Request::Discover) {
        return (kind == [2]).then_some(Reply::Offer(ip(&p[16..20])?, server));
    }
    if kind == [6] {
        return Some(Reply::Nak);
    }
    if kind != [5] {
        return None;
    }
    let address = ip(&p[16..20])?;
    match request {
        Request::Select(a, _) | Request::Renew(a) if a == address => {}
        _ => return None,
    }
    let number = |i: usize| Some(u32::from_be_bytes(opts[i]?.try_into().ok()?));
    let mask = number(1)?;
    let prefix = mask.leading_ones() as u8;
    if prefix == 0 || mask.count_ones() != prefix as u32 {
        return None;
    }
    let hosts = !mask;
    if prefix < 31 && [0, hosts].contains(&(u32::from(address) & hosts)) {
        return None;
    }
    let list = |i: usize| {
        let data = opts[i].unwrap_or_default();
        data.chunks(4).map(ip).collect::<Option<Vec<_>>>()
    };
    let gateway = list(3)?.first().copied();
    let dns = list(6)?;
    let lease_seconds = number(51)?;
    if lease_seconds < 3 {
        return None;
    }
    let half = lease_seconds / 2;
    let late = (lease_seconds as u64 * 7 / 8) as u32;
    let (renew_seconds, rebind_seconds) =
        match (number(58).unwrap_or(half), number(59).unwrap_or(late)) {
            (a, b) if 0 < a && a < b && b < lease_seconds => (a, b),
            _ => (half, late),
        };
    Some(Reply::Ack(Lease {
        address,
        server,
        prefix,
        gateway,
        dns,
        lease_seconds,
        renew_seconds,
        rebind_seconds,
    }))
}
#[cfg(test)]
mod tests {
    use super::*;
    const MAC: [u8; 6] = [2; 6];
    const ID: [u8; 4] = [3; 4];
    const IP: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 10);
    const SERVER: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
    fn response(kind: u8) -> Vec<u8> {
        let mut p = packet(MAC, ID, Request::Discover);
        p.truncate(240);
        p[0] = 2;
        p[16..20].copy_from_slice(&IP.octets());
        p.extend([
            53, 1, kind, 54, 4, 192, 0, 2, 1, 1, 4, 255, 255, 255, 0, 51, 4, 0, 0, 0, 80, 3, 4,
            192, 0, 2, 1, 6, 8, 192, 0, 2, 2, 192, 0, 2, 3, 255,
        ]);
        p
    }
    #[test]
    fn offer_ack_and_timers() {
        assert!(matches!(
            parse(&response(2), MAC, ID, Request::Discover, None),
            Some(Reply::Offer(IP, SERVER))
        ));
        let Some(Reply::Ack(l)) = parse(
            &response(5),
            MAC,
            ID,
            Request::Select(IP, SERVER),
            Some(SERVER),
        ) else {
            panic!()
        };
        assert_eq!((l.prefix, l.renew_seconds, l.rebind_seconds), (24, 40, 70));
        assert_eq!(l.gateway, Some(SERVER));
        assert_eq!(l.dns.len(), 2)
    }
    #[test]
    fn rebind_accepts_new_server_and_nak() {
        let req = Request::Renew(IP);
        assert!(parse(&response(6), MAC, ID, req, Some(IP)).is_none());
        assert!(matches!(
            parse(&response(6), MAC, ID, req, None),
            Some(Reply::Nak)
        ));
        assert!(matches!(
            parse(&response(5), MAC, ID, req, None),
            Some(Reply::Ack(_))
        ))
    }
    #[test]
    fn reject_truncation_and_unrelated_transactions() {
        let p = response(5);
        let req = Request::Renew(IP);
        for i in 0..p.len() {
            assert!(parse(&p[..i], MAC, ID, req, None).is_none())
        }
        assert!(parse(&p, MAC, [0; 4], req, None).is_none());
        assert!(parse(&p, [0; 6], ID, req, None).is_none())
    }
    #[test]
    fn release_identifies_current_lease() {
        let p = packet(MAC, ID, Request::Release(IP, SERVER));
        assert_eq!(&p[12..16], &IP.octets());
        assert_eq!(&p[240..243], &[53, 1, 7]);
        assert!(p.windows(6).any(|w| w == [54, 4, 192, 0, 2, 1]))
    }
}
