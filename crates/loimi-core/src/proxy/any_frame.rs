//! AnyTLS v2 wire encoding. See docs/research/anytls.md for reference vectors.
use sha2::{Digest, Sha256};
use std::{io, net::SocketAddr};
use tokio::io::{AsyncRead, AsyncReadExt};

pub(super) fn auth(password: &str, len: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(34 + usize::from(len));
    out.extend(Sha256::digest(password.as_bytes()));
    out.extend(len.to_be_bytes());
    out.resize(34 + usize::from(len), 0);
    out
}
pub(super) fn settings(md5: &str) -> Vec<u8> {
    let data = format!(
        "v=2\nclient=loimi/{}\npadding-md5={md5}",
        env!("CARGO_PKG_VERSION")
    );
    frame(4, 0, data.as_bytes()).unwrap()
}
pub(super) fn frame(cmd: u8, id: u32, data: &[u8]) -> io::Result<Vec<u8>> {
    let length = u16::try_from(data.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut out = Vec::with_capacity(7 + data.len());
    out.push(cmd);
    out.extend(id.to_be_bytes());
    out.extend(length.to_be_bytes());
    out.extend_from_slice(data);
    Ok(out)
}

pub(super) fn open(id: u32, target: SocketAddr) -> Vec<u8> {
    let mut addr = Vec::with_capacity(19);
    match target {
        SocketAddr::V4(v4) => {
            addr.push(1);
            addr.extend(v4.ip().octets());
        }
        SocketAddr::V6(v6) => {
            addr.push(4);
            addr.extend(v6.ip().octets());
        }
    }
    addr.extend(target.port().to_be_bytes());
    open_request(id, &addr)
}
pub(super) fn open_request(id: u32, addr: &[u8]) -> Vec<u8> {
    let mut out = frame(1, id, &[]).expect("empty SYN");
    out.extend(frame(2, id, addr).expect("SOCKS address fits a single frame"));
    out
}

/// Keep one reader per session. Cancelling this future can consume a partial frame.
pub(super) async fn read<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<(u8, u32, Vec<u8>)> {
    let cmd = r.read_u8().await?;
    let id = r.read_u32().await?;
    let len = r.read_u16().await?;
    let mut data = vec![0; usize::from(len)];
    r.read_exact(&mut data).await?;
    Ok((cmd, id, data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    #[test]
    fn reference_vectors() {
        let mut expected = [0u8; 64];
        expected[..32].copy_from_slice(&[
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ]);
        expected[33] = 30;
        assert_eq!(auth("abc", 30), expected);
        assert_eq!(
            open(1, "192.0.2.1:443".parse().unwrap()),
            [
                1, 0, 0, 0, 1, 0, 0, 2, 0, 0, 0, 1, 0, 7, 1, 192, 0, 2, 1, 1, 187
            ]
        );
        assert_eq!(
            frame(10, 0, b"v=2").unwrap(),
            [10, 0, 0, 0, 0, 0, 3, 118, 61, 50]
        );
        assert_eq!(frame(7, 1, b"").unwrap(), [7, 0, 0, 0, 1, 0, 0]);
        assert_eq!(frame(7, 1, b"no").unwrap(), [7, 0, 0, 0, 1, 0, 2, 110, 111]);
        assert_eq!(frame(3, 1, b"").unwrap(), [3, 0, 0, 0, 1, 0, 0]);
    }
    #[tokio::test]
    async fn fragmented_settings_and_ipv6_open() {
        let mut bytes = settings("75cff2ad89aadf5e257059ee571ebe11");
        bytes.extend(open(0x01020304, "[::1]:53".parse().unwrap()));
        let (mut tx, mut rx) = tokio::io::duplex(1);
        let write = async move { tx.write_all(&bytes).await.unwrap() };
        let receive = async {
            let (cmd, id, data) = read(&mut rx).await.unwrap();
            assert_eq!((cmd, id), (4, 0));
            assert_eq!(
                String::from_utf8(data).unwrap(),
                format!(
                    "v=2\nclient=loimi/{}\npadding-md5=75cff2ad89aadf5e257059ee571ebe11",
                    env!("CARGO_PKG_VERSION")
                )
            );
            assert_eq!(read(&mut rx).await.unwrap(), (1, 0x01020304, vec![]));
            assert_eq!(
                read(&mut rx).await.unwrap(),
                (
                    2,
                    0x01020304,
                    vec![4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 53]
                )
            );
        };
        tokio::join!(write, receive);
    }
    #[tokio::test]
    async fn lengths_and_truncation() {
        let data = vec![42; 65536];
        assert_eq!(
            frame(2, 1, &data).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        let bytes = frame(2, u32::MAX, &data[..65535]).unwrap();
        assert_eq!(
            read(&mut bytes.as_slice()).await.unwrap(),
            (2, u32::MAX, data[..65535].to_vec())
        );
        for i in [0, 1, 4, 6, 7, bytes.len() - 1] {
            assert_eq!(
                read(&mut &bytes[..i]).await.unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof
            );
        }
    }
}
