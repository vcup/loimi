use super::policy::normalize;

pub(super) const LIMIT: usize = 16 * 1024;

/// Inspect a bounded prefix. Missing or encrypted names yield no match.
pub fn sniff_domain(data: &[u8]) -> Option<String> {
    completed(data).flatten()
}

/// Outer None means we still lack a complete message. Once the first
/// ClientHello or HTTP header ends, never wait for a second routing hint.
pub(super) fn completed(data: &[u8]) -> Option<Option<String>> {
    let data = &data[..data.len().min(LIMIT)];
    if data.first() == Some(&22) {
        return sni(data);
    }
    let end = data.windows(4).position(|w| w == b"\r\n\r\n")?;
    Some(http_host(&data[..end]))
}

fn http_host(header: &[u8]) -> Option<String> {
    let mut lines = std::str::from_utf8(header).ok()?.split("\r\n");
    let request = lines.next()?;
    if !request.ends_with(" HTTP/1.1") && !request.ends_with(" HTTP/1.0") {
        return None;
    }
    let mut host = None;
    for line in lines {
        let (key, value) = line.split_once(':')?;
        if key.eq_ignore_ascii_case("host") {
            if host.is_some() {
                return None;
            }
            let name = match value.trim().split_once(':') {
                Some((name, port)) => {
                    port.parse::<u16>().ok()?;
                    name
                }
                None => value.trim(),
            };
            host = Some(normalize(name)?);
        }
    }
    host
}
fn vector<'a>(data: &mut &'a [u8], width: usize) -> Option<&'a [u8]> {
    let size = data
        .split_off(..width)?
        .iter()
        .fold(0usize, |n, b| n * 256 + usize::from(*b));
    data.split_off(..size)
}
fn sni(mut data: &[u8]) -> Option<Option<String>> {
    // Even the four-byte handshake header may span multiple records.
    let mut handshake = Vec::new();
    loop {
        let header = data.split_off(..3)?;
        if !matches!(header, [22, 3, 0..=3]) {
            return None;
        }
        let record = vector(&mut data, 2)?;
        if record.is_empty() {
            return None;
        }
        if handshake.is_empty() && record.len() >= 4 {
            let size = hello_size(record)?;
            if size <= record.len() {
                return Some(parse_hello(&record[4..size]));
            }
        }
        handshake.extend_from_slice(record);
        if handshake.len() >= 4 {
            let size = hello_size(&handshake)?;
            if size <= handshake.len() {
                return Some(parse_hello(&handshake[4..size]));
            }
        }
    }
}

fn hello_size(bytes: &[u8]) -> Option<usize> {
    let [1, 0, hi, lo, ..] = *bytes else {
        return None;
    };
    let size = usize::from(u16::from_be_bytes([hi, lo])) + 4;
    (size <= LIMIT - 5).then_some(size)
}

fn parse_hello(bytes: &[u8]) -> Option<String> {
    let mut hello = bytes.get(34..)?;
    vector(&mut hello, 1)?;
    vector(&mut hello, 2)?;
    vector(&mut hello, 1)?;
    let mut extensions = vector(&mut hello, 2)?;
    if !hello.is_empty() {
        return None;
    }
    let mut result = None;
    while !extensions.is_empty() {
        let kind = extensions.split_off(..2)?;
        let mut ext = vector(&mut extensions, 2)?;
        // An outer name may identify a cover service. GREASE is indistinguishable here.
        if kind == [0xfe, 0x0d] {
            return None;
        }
        if kind == [0, 0] {
            let mut list = vector(&mut ext, 2)?;
            if result.is_some() || !ext.is_empty() || list.split_off_first()? != &0 {
                return None;
            }
            let host = std::str::from_utf8(vector(&mut list, 2)?).ok()?;
            if host.parse::<std::net::IpAddr>().is_ok() || host.ends_with('.') {
                return None;
            }
            result = Some(normalize(host)?);
            if !list.is_empty() {
                return None;
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hello() -> Vec<u8> {
        let mut h = vec![1, 0, 0, 55, 3, 3];
        h.extend([0; 32]);
        h.extend([
            0, 0, 2, 19, 1, 1, 0, 0, 12, 0, 0, 0, 8, 0, 6, 0, 0, 3, 65, 46, 98,
        ]);
        h
    }
    fn record(h: &[u8]) -> Vec<u8> {
        let mut r = vec![22, 3, 1];
        r.extend((h.len() as u16).to_be_bytes());
        r.extend(h);
        r
    }
    #[test]
    fn reject_literal_sni() {
        let mut h = hello();
        h.truncate(56);
        h.extend_from_slice(b"192.0.2.1");
        for i in [3, 46, 50, 52, 55] {
            h[i] += 6;
        }
        assert_eq!(sniff_domain(&record(&h)), None);
    }
    #[test]
    fn split_anywhere() {
        let h = hello();
        for split in 1..h.len() {
            let wire = [record(&h[..split]), record(&h[split..])].concat();
            for end in 0..wire.len() {
                assert_eq!(sniff_domain(&wire[..end]), None);
            }
            assert_eq!(sniff_domain(&wire).as_deref(), Some("a.b"));
        }
        let wire: Vec<_> = h.chunks(1).flat_map(record).collect();
        assert_eq!(sniff_domain(&wire).as_deref(), Some("a.b"));
    }
    #[test]
    fn complete_cover_name_does_not_wait_for_another_record() {
        let mut h = hello();
        h[3] += 5;
        h[46] += 5;
        let mut wire = record(&h);
        let end = record(&[0xfe, 0x0d, 0, 1, 0]);
        for byte in end {
            assert_eq!(completed(&wire), None);
            wire.push(byte);
        }
        assert_eq!(completed(&wire), Some(None));
        wire.extend(record(&hello()));
        assert_eq!(completed(&wire), Some(None));
    }
    #[test]
    fn ech_outer_name_is_not_a_routing_hint() {
        for offset in [47, 59] {
            let mut h = hello();
            let ext = [0xfe, 0x0d, 0, 1, 0];
            h[3] += 5;
            h[46] += 5;
            h.splice(offset..offset, ext);
            assert_eq!(sniff_domain(&record(&h)), None);
        }
    }
    #[test]
    fn reject_invalid_records() {
        let h = hello();
        for bad in [
            vec![23, 3, 1, 0, 1, 0],
            record(&[]),
            vec![22, 3, 3, 255, 255],
        ] {
            let wire = [record(&h[..3]), bad, record(&h[3..])].concat();
            assert_eq!(sniff_domain(&wire), None);
        }
        let mut h = h;
        h[1] = 1;
        assert_eq!(sniff_domain(&record(&h)), None);
    }
    #[test]
    fn http_headers() {
        let mut request = b"GET / HTTP/1.1\r\nHost: Foo.Org:80\r\n".to_vec();
        assert_eq!(sniff_domain(&request), None);
        request.extend(b"\r\n");
        assert_eq!(sniff_domain(&request).as_deref(), Some("foo.org"));
        assert_eq!(
            sniff_domain(b"GET / HTTP/1.1\r\nHost: a\r\nHost: b\r\n\r\n"),
            None
        );
        let long = format!(
            "GET / HTTP/1.1\r\nX: {}\r\nHost: a\r\n\r\n",
            "x".repeat(LIMIT)
        );
        assert_eq!(sniff_domain(long.as_bytes()), None);
    }
}
