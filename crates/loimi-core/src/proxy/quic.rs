//! Bounded client Initial inspection (RFC 9001 and RFC 9369). Public SNI is
//! only a routing hint. Keep one Initial per flow until a result or error.
use super::sniff;
use tokio_rustls::rustls::{
    Side,
    crypto::ring::cipher_suite::TLS13_AES_128_GCM_SHA256,
    quic::{Keys, Version},
};

fn keys(version: Version, id: &[u8]) -> Option<Keys> {
    Some(
        TLS13_AES_128_GCM_SHA256
            .tls13()?
            .quic_suite()?
            .keys(id, Side::Client, version),
    )
}
fn varint(input: &mut &[u8]) -> Option<usize> {
    let byte = *input.split_off_first()?;
    let len = 1usize << (byte >> 6);
    input
        .split_off(..len - 1)?
        .iter()
        .try_fold(usize::from(byte & 63), |v, b| {
            v.checked_mul(256)?.checked_add(usize::from(*b))
        })
}
fn cid<'a>(input: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = usize::from(*input.split_off_first()?);
    if len > 20 {
        return None;
    }
    input.split_off(..len)
}

#[cfg(test)]
fn domain(packet: &[u8]) -> Option<String> {
    Initial::default().push(packet).ok().flatten()
}

#[derive(Default)]
pub(super) struct Initial {
    identity: Option<(u8, Vec<u8>)>,
    bytes: Vec<u8>,
    present: Vec<u8>,
    contiguous: usize,
    done: bool,
}

impl Initial {
    pub(super) fn push(&mut self, packet: &[u8]) -> Result<Option<String>, ()> {
        if self.done {
            return Err(());
        }
        self.done = true;
        let result = self.packet(packet).ok_or(())?;
        self.done = result.is_some();
        Ok(result)
    }
    fn packet(&mut self, packet: &[u8]) -> Option<Option<String>> {
        if !(1200..=sniff::LIMIT).contains(&packet.len()) {
            return None;
        }
        // The minimum size applies to the datagram, not each coalesced packet.
        let mut remaining = packet;
        for _ in 0..4 {
            let (used, hint) = self.initial(remaining)?;
            remaining = &remaining[used..];
            if hint.is_some() || remaining.is_empty() || remaining[0] >> 4 != packet[0] >> 4 {
                return Some(hint);
            }
        }
        None
    }
    fn initial(&mut self, packet: &[u8]) -> Option<(usize, Option<String>)> {
        let mut rest = packet;
        let mut first = *rest.split_off_first()?;
        let version = match (first >> 4, rest.split_off(..4)?) {
            (12, [0, 0, 0, 1]) => Version::V1,
            (13, [0x6b, 0x33, 0x43, 0xcf]) => Version::V2,
            _ => return None,
        };
        let id = cid(&mut rest)?;
        if id.len() < 8 {
            return None;
        }
        if let Some((kind, dcid)) = &self.identity
            && (*kind != first >> 4 || dcid != id)
        {
            return None;
        }
        cid(&mut rest)?;
        let token = varint(&mut rest)?;
        rest.split_off(..token)?;
        let size = varint(&mut rest)?;
        let prefix = packet.len() - rest.len();
        let body = rest.get(..size)?;
        let sample = body.get(4..20)?;
        let key = keys(version, id)?.local;
        let mut pn: [u8; 4] = body[..4].try_into().ok()?;
        key.header
            .decrypt_in_place(sample, &mut first, &mut pn)
            .ok()?;
        if first & 12 != 0 {
            return None;
        }
        let pn = &pn[..usize::from(first & 3) + 1];
        let number = pn.iter().fold(0u64, |n, b| n * 256 + u64::from(*b));
        let mut buf = packet[..prefix + size].to_vec();
        buf[0] = first;
        let (header, data) = buf.split_at_mut(prefix + pn.len());
        header[prefix..].copy_from_slice(pn);
        let frames = key.packet.decrypt_in_place(number, header, data).ok()?;

        self.identity
            .get_or_insert_with(|| (first >> 4, id.to_vec()));
        Some((prefix + size, self.crypto(frames)?))
    }

    fn has(&self, i: usize) -> bool {
        self.present
            .get(i / 8)
            .is_some_and(|b| b & (1 << (i % 8)) != 0)
    }

    fn crypto(&mut self, mut frames: &[u8]) -> Option<Option<String>> {
        let mut has_crypto = false;
        while !frames.is_empty() {
            match varint(&mut frames)? {
                0 | 1 => {}
                kind @ (2 | 3) => {
                    // RFC 9000 §19.3: validate descending inclusive ACK ranges.
                    let largest = varint(&mut frames)?;
                    varint(&mut frames)?;
                    let count = varint(&mut frames)?;
                    let mut low = largest.checked_sub(varint(&mut frames)?)?;
                    for _ in 0..count {
                        low = low
                            .checked_sub(2)?
                            .checked_sub(varint(&mut frames)?)?
                            .checked_sub(varint(&mut frames)?)?;
                    }
                    if kind == 3 {
                        for _ in 0..3 {
                            varint(&mut frames)?;
                        }
                    }
                }
                6 => {
                    let offset = varint(&mut frames)?;
                    let size = varint(&mut frames)?;
                    let end = offset.checked_add(size)?;
                    if size == 0 || end > sniff::LIMIT - 5 {
                        return None;
                    }
                    let chunk = frames.split_off(..size)?;
                    if end > self.bytes.len() {
                        self.present.resize(end.div_ceil(8), 0);
                        self.bytes.resize(end, 0);
                    }
                    for (i, &byte) in (offset..end).zip(chunk) {
                        if self.has(i) && self.bytes[i] != byte {
                            return None;
                        }
                        self.present[i / 8] |= 1 << (i % 8);
                        self.bytes[i] = byte;
                    }
                    has_crypto = true;
                }
                _ => return None,
            }
        }
        if !has_crypto {
            return Some(None);
        }
        while self.has(self.contiguous) {
            self.contiguous += 1;
        }
        if self.contiguous > 0 && self.bytes[0] != 1 || self.contiguous > 1 && self.bytes[1] != 0 {
            return None;
        }
        if self.contiguous < 4 {
            return Some(None);
        }
        let len = usize::from(u16::from_be_bytes([self.bytes[2], self.bytes[3]])) + 4;
        if !(45..=sniff::LIMIT - 5).contains(&len) || self.bytes.len() > len {
            return None;
        }
        if self.contiguous < len {
            return Some(None);
        }
        let mut record = vec![22, 3, 3];
        record.extend((len as u16).to_be_bytes());
        record.extend_from_slice(&self.bytes);
        sniff::sniff_domain(&record).map(Some)
    }
}

#[cfg(test)]
fn crypto(frames: &[u8]) -> Option<String> {
    Initial::default().crypto(frames).flatten()
}
#[cfg(test)]
mod tests {
    use super::*;
    fn hello() -> Vec<u8> {
        let mut body = vec![1, 0, 0, 55, 3, 3];
        body.extend([0; 32]);
        body.extend([
            0, 0, 2, 19, 1, 1, 0, 0, 12, 0, 0, 0, 8, 0, 6, 0, 0, 3, 65, 46, 98,
        ]);

        body
    }
    fn initial(version: Version) -> Vec<u8> {
        fragment(version, b"abcdefgh", 7, 0, &hello())
    }
    fn fragment(version: Version, id: &[u8; 8], number: u8, offset: u8, data: &[u8]) -> Vec<u8> {
        let mut body = vec![6, offset, data.len() as u8];
        body.extend(data);
        let mut packet = match version {
            Version::V1 => vec![0xc0, 0, 0, 0, 1],
            Version::V2 => vec![0xd0, 0x6b, 0x33, 0x43, 0xcf],
            _ => unreachable!(),
        };

        packet.push(8);
        packet.extend(id);
        packet.extend([0, 0]);
        let size = 1200 - packet.len() - 2;
        packet.extend((0x4000 | size as u16).to_be_bytes());
        packet.push(number);
        body.resize(size - 17, 0);
        let k = keys(version, id).unwrap().local;
        let tag = k
            .packet
            .encrypt_in_place(number.into(), &packet, &mut body)
            .unwrap();
        let (first, pn) = packet.split_at_mut(1);
        k.header
            .encrypt_in_place(
                &body[3..19],
                &mut first[0],
                pn.last_chunk_mut::<1>().unwrap(),
            )
            .unwrap();
        packet.extend(body);
        packet.extend(tag.as_ref());
        packet
    }
    #[test]
    fn rfc_client_initial_vectors() {
        // Published protected packets, independent of the local packet builder.
        // https://www.rfc-editor.org/rfc/rfc9001.html#section-a.2
        // https://www.rfc-editor.org/rfc/rfc9369.html#section-a.2
        for hex in [
            include_str!("vectors/rfc9001-a2.hex"),
            include_str!("vectors/rfc9369-a2.hex"),
        ] {
            let mut bytes: Vec<u8> = hex
                .lines()
                .flat_map(|line| {
                    assert!(line.len().is_multiple_of(2));
                    (0..line.len())
                        .step_by(2)
                        .map(move |i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
                })
                .collect();
            assert_eq!(bytes.len(), 1200);
            assert_eq!(domain(&bytes).as_deref(), Some("example.com"));
            bytes[1199] ^= 1;
            assert_eq!(domain(&bytes), None);
        }
    }
    #[test]
    fn ack_and_coalesced_initials() {
        let h = hello();
        for v in [Version::V1, Version::V2] {
            let mut packet = fragment(v, b"abcdefgh", 1, 0, &h[..30]);
            packet.extend(fragment(v, b"abcdefgh", 2, 30, &h[30..]));
            assert_eq!(domain(&packet).as_deref(), Some("a.b"));
        }
    }
    #[test]
    fn ack_ranges_and_ecn() {
        let h = hello();
        let mut frames = vec![6, 0, h.len() as u8];
        frames.extend(h);
        for ack in [&[2, 0, 0, 0, 0][..], &[3, 6, 0, 1, 1, 0, 2, 0, 0, 0]] {
            assert_eq!(
                crypto(&[frames.as_slice(), ack].concat()).as_deref(),
                Some("a.b")
            );
        }
        for bad in [
            &[2, 0, 0, 0, 1][..],
            &[2, 0, 0, 1, 0, 0, 0],
            &[3, 0, 0, 0, 0],
        ] {
            assert!(crypto(&[frames.as_slice(), bad].concat()).is_none());
        }
    }
    #[test]
    fn authenticated_initial() {
        for v in [Version::V1, Version::V2] {
            let mut p = initial(v);
            assert_eq!(domain(&p).as_deref(), Some("a.b"));
            for len in 0..p.len() {
                assert!(domain(&p[..len]).is_none())
            }
            p[59] ^= 1;
            assert!(domain(&p).is_none());
        }
    }
    #[test]
    fn reject_partial_or_invalid() {
        for data in [&[6, 0, 1, 1][..], &[6, 1, 0], &[6, 0, 0xff], &[3], &[0, 1]] {
            assert!(crypto(data).is_none())
        }
        let mut p = initial(Version::V1);
        p[5] = 255;
        assert_eq!(domain(&p), None);
        assert_eq!(domain(&vec![0; sniff::LIMIT + 1]), None);
    }

    #[test]
    fn reorder_overlap_and_reject() {
        let h = hello();
        for (v, other) in [(Version::V1, Version::V2), (Version::V2, Version::V1)] {
            let id = b"abcdefgh";
            let a = fragment(v, id, 1, 0, &h[..30]);
            let b = fragment(v, id, 2, 25, &h[25..]);
            for (first, last) in [(&a, &b), (&b, &a)] {
                let mut init = Initial::default();
                assert_eq!(init.push(first), Ok(None));
                assert_eq!(init.push(first), Ok(None));
                assert_eq!(init.push(last), Ok(Some("a.b".into())));
            }
            let mut bad = b.clone();
            bad[45] ^= 1;
            for rejected in [
                bad,
                fragment(v, id, 3, 0, &[2]),
                fragment(other, id, 3, 30, &h[30..]),
                fragment(v, b"12345678", 3, 30, &h[30..]),
                fragment(v, id, 3, 61, &[1]),
            ] {
                let mut init = Initial::default();
                assert_eq!(init.push(&a), Ok(None));
                assert_eq!(init.push(&rejected), Err(()));
                assert_eq!(init.push(&b), Err(()));
            }
        }
    }
    #[test]
    fn reject_oversize() {
        for frame in [
            &[6, 0x7f, 0xff, 1, 1][..],
            &[6, 0, 4, 1, 0, 0x40, 0],
            &[6, 0, 4, 1, 0, 0, 1],
        ] {
            assert_eq!(Initial::default().crypto(frame), None);
        }
    }
}
