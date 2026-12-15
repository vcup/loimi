//! Stateless client Initial inspection (RFC 9001 and RFC 9369). Public SNI is
//! only a routing hint. Never keep partial CRYPTO data across datagrams.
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

pub(super) fn domain(packet: &[u8]) -> Option<String> {
    if !(1200..=sniff::LIMIT).contains(&packet.len()) {
        return None;
    }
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
    crypto(frames)
}

fn crypto(mut frames: &[u8]) -> Option<String> {
    // Adapt contiguous CRYPTO to the bounded TLS record parser.
    let mut record = vec![22, 3, 3, 0, 0];
    while !frames.is_empty() {
        match varint(&mut frames)? {
            0 | 1 => {} // PADDING or PING
            6 => {
                if varint(&mut frames)? != record.len() - 5 {
                    return None;
                }
                let size = varint(&mut frames)?;
                record.extend_from_slice(frames.split_off(..size)?);
            }
            _ => return None,
        }
    }
    let len = u16::try_from(record.len() - 5).ok()?;
    record[3..5].copy_from_slice(&len.to_be_bytes());
    sniff::sniff_domain(&record)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn initial(version: Version) -> Vec<u8> {
        let mut packet = match version {
            Version::V1 => vec![0xc0, 0, 0, 0, 1],
            Version::V2 => vec![0xd0, 0x6b, 0x33, 0x43, 0xcf],
            _ => unreachable!(),
        };
        let id = b"abcdefgh";
        packet.push(8);
        packet.extend(id);
        packet.extend([0, 0]);
        let size = 1200 - packet.len() - 2;
        packet.extend((0x4000 | size as u16).to_be_bytes());
        packet.push(7);
        let mut body = vec![6, 0, 59, 1, 0, 0, 55, 3, 3];
        body.extend([0; 32]);
        body.extend([
            0, 0, 2, 19, 1, 1, 0, 0, 12, 0, 0, 0, 8, 0, 6, 0, 0, 3, 65, 46, 98,
        ]);
        body.resize(size - 17, 0);
        let k = keys(version, id).unwrap().local;
        let tag = k.packet.encrypt_in_place(7, &packet, &mut body).unwrap();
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
}
