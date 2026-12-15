//! VMess AEAD headers. Fixed inputs and expected bytes: docs/research/vmess-aead.md.
use aes::{Aes128, cipher::BlockCipherEncrypt};
use aes_gcm::{
    Aes128Gcm, KeyInit,
    aead::{Aead, Payload},
};
use md5::{Digest as _, Md5};
use sha2::{Digest as _, Sha256};
use std::{
    io::{self, Read},
    net::SocketAddr,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncRead, AsyncReadExt};

pub(super) struct Keys {
    pub(super) tx_key: [u8; 16],
    pub(super) tx_iv: [u8; 16],
    pub(super) rx_key: [u8; 16],
    pub(super) rx_iv: [u8; 16],
    marker: u8,
}

// Each path segment wraps the previous hash as HMAC’s underlying hash.
// All labels, AuthIDs and nonces in these fixed paths fit one SHA-256 block.
fn nested(data: &[u8], path: &[&[u8]]) -> [u8; 32] {
    let Some((label, rest)) = path.split_last() else {
        return Sha256::digest(data).into();
    };
    let hash = |pad: u8, input: &[u8]| {
        let mut block = vec![pad; 64];
        for (b, x) in block.iter_mut().zip(*label) {
            *b ^= x;
        }
        block.extend_from_slice(input);
        nested(&block, rest)
    };
    hash(0x5c, &hash(0x36, data))
}
fn derive<const N: usize>(data: &[u8], path: &[&[u8]]) -> [u8; N] {
    let paths = [&[b"VMess AEAD KDF".as_slice()][..], path].concat();
    nested(data, &paths)[..N].try_into().unwrap()
}

pub(super) fn request(
    uuid: [u8; 16],
    target: SocketAddr,
    udp: bool,
    chacha: bool,
    masking: bool,
    padding: bool,
) -> io::Result<(Vec<u8>, Keys)> {
    if padding && !masking {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let options = 1 | (u8::from(masking) << 2) | (u8::from(padding) << 3);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    let mut seed = [0; 45];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut seed)?;
    encode(uuid, target, udp, chacha, options, now, seed)
}

fn encode(
    uuid: [u8; 16],
    target: SocketAddr,
    udp: bool,
    chacha: bool,
    options: u8,
    now: u64,
    seed: [u8; 45],
) -> io::Result<(Vec<u8>, Keys)> {
    let tx_iv: [u8; 16] = seed[..16].try_into().unwrap();
    let tx_key: [u8; 16] = seed[16..32].try_into().unwrap();
    let marker = seed[32];
    let nonce = &seed[33..41];
    let keys = Keys {
        tx_iv,
        tx_key,
        marker,
        rx_key: Sha256::digest(tx_key)[..16].try_into().unwrap(),
        rx_iv: Sha256::digest(tx_iv)[..16].try_into().unwrap(),
    };
    let cmd = Md5::new()
        .chain_update(uuid)
        .chain_update(b"c48619fe-8f02-49e0-b9e9-edf763e17e21")
        .finalize();
    let mut aid = aes::Block::default();
    aid[..8].copy_from_slice(&now.to_be_bytes());
    aid[8..12].copy_from_slice(&seed[41..]);
    let crc = crc32fast::hash(&aid[..12]);
    aid[12..].copy_from_slice(&crc.to_be_bytes());
    Aes128::new(&derive::<16>(&cmd, &[b"AES Auth ID Encryption"]).into()).encrypt_block(&mut aid);

    let mut header = vec![1];
    header.extend(tx_iv);
    header.extend(tx_key);
    // ChunkStream, no padding, AES-128-GCM, reserved, command.
    header.extend([
        marker,
        options,
        if chacha { 4 } else { 3 },
        0,
        if udp { 2 } else { 1 },
    ]);
    header.extend(target.port().to_be_bytes());
    match target {
        SocketAddr::V4(a) => {
            header.push(1);
            header.extend(a.ip().octets());
        }
        SocketAddr::V6(a) => {
            header.push(3);
            header.extend(a.ip().octets());
        }
    }
    let checksum = header.iter().fold(2166136261u32, |h, b| {
        (h ^ u32::from(*b)).wrapping_mul(16777619)
    });
    header.extend(checksum.to_be_bytes());
    let seal = |key: &[u8], iv: &[u8], msg: &[u8]| {
        let k = derive::<16>(&cmd, &[key, &aid, nonce]);
        let n = derive::<12>(&cmd, &[iv, &aid, nonce]);
        Aes128Gcm::new(&k.into())
            .encrypt(&n.into(), Payload { msg, aad: &aid })
            .map_err(|_| io::ErrorKind::InvalidInput)
    };
    let mut out = aid.to_vec();
    out.extend(seal(
        b"VMess Header AEAD Key_Length",
        b"VMess Header AEAD Nonce_Length",
        &(header.len() as u16).to_be_bytes(),
    )?);
    out.extend(nonce);
    out.extend(seal(
        b"VMess Header AEAD Key",
        b"VMess Header AEAD Nonce",
        &header,
    )?);
    Ok((out, keys))
}

pub(super) async fn response(r: &mut (impl AsyncRead + Unpin), keys: &Keys) -> io::Result<()> {
    let open = |key: &[u8], iv: &[u8], data: &[u8]| {
        let k = derive::<16>(&keys.rx_key, &[key]);
        let n = derive::<12>(&keys.rx_iv, &[iv]);
        Aes128Gcm::new(&k.into())
            .decrypt(&n.into(), data)
            .map_err(|_| io::ErrorKind::InvalidData)
    };
    let mut length = [0; 18];
    r.read_exact(&mut length).await?;
    let size = open(
        b"AEAD Resp Header Len Key",
        b"AEAD Resp Header Len IV",
        &length,
    )?;
    // Only a basic reply without a command or optional fields is supported.
    if size != [0, 4] {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = [0; 20];
    r.read_exact(&mut data).await?;
    let reply = open(b"AEAD Resp Header Key", b"AEAD Resp Header IV", &data)?;
    if reply != [keys.marker, 0, 0, 0] {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn v2fly_kdf_value() {
        // https://github.com/v2fly/v2ray-core/blob/master/proxy/vmess/aead/kdf_test.go
        let result = derive::<32>(
            b"Demo Key for KDF Value Test",
            &[
                b"Demo Path for KDF Value Test",
                b"Demo Path for KDF Value Test2",
                b"Demo Path for KDF Value Test3",
            ],
        );
        assert_eq!(
            result.as_slice(),
            bytes("53e9d7e1bd7bd25022b71ead07d8a596efc8a845c7888652fd684b4903dc8892")
        );
    }
    const REPLY: &str =
        "9bdfb1639712b6a6348d0087b8d1af379ecf70afb5ebb377066e79586918c758b5afc6888061";
    fn bytes(s: &str) -> Vec<u8> {
        s.as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap())
            .collect()
    }
    fn fixture(udp: bool) -> (Vec<u8>, Keys) {
        let mut seed = [0; 45];
        seed[..32].copy_from_slice(&(0..32).collect::<Vec<_>>());
        seed[32] = 0x42;
        seed[33..].copy_from_slice(&[0, 1, 2, 3, 4, 5, 6, 7, 1, 2, 3, 4]);
        encode(
            std::array::from_fn(|i| i as u8),
            if udp {
                "[2001:db8::1]:53"
            } else {
                "192.0.2.1:443"
            }
            .parse()
            .unwrap(),
            udp,
            false,
            1,
            1700000000,
            seed,
        )
        .unwrap()
    }
    #[test]
    fn ipv6_udp() {
        assert_eq!(
            fixture(true).0,
            bytes(
                "8313afe544ca794a6ab2b91835f1b57734dc5e9916404d86ad3c584afe348fd58ac0000102030405060743ba9112738f8be1e0d9d654d0b544b4a4d6f80ab8a23a5cd67e5dadd8e23ae887dacce29d2bf2578cdcecceaad41577dca058ad85bc33d50fb879dcb97cad642a683cc3f81a789eb1d25ded42"
            )
        );
    }
    #[tokio::test]
    async fn reference_headers() {
        let (wire, keys) = fixture(false);
        assert_eq!(
            wire,
            bytes(
                "8313afe544ca794a6ab2b91835f1b57734d09671b11e7d941b454cca301581ce519f000102030405060743ba9112738f8be1e0d9d654d0b544b4a4d6f80ab8a23a5cd67e5dadd8e23ae887dacce29d28f3d98e3cedc113100396e1484f3af55b44c347b1d6f515184e208a"
            )
        );
        let mut data = bytes(REPLY);
        data.push(0xff);
        let mut input = data.as_slice();
        response(&mut input, &keys).await.unwrap();
        assert_eq!(input, &[0xff]);
    }
    #[tokio::test]
    async fn reject_bad_headers() {
        let (_, mut keys) = fixture(false);
        let data = bytes(REPLY);
        for i in [0, 17, 18, 37] {
            let mut bad = data.clone();
            bad[i] ^= 1;
            assert_eq!(
                response(&mut bad.as_slice(), &keys)
                    .await
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
        for n in [0, 17, 18, 37] {
            assert_eq!(
                response(&mut &data[..n], &keys).await.unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof
            );
        }
        keys.marker ^= 1;
        assert!(response(&mut data.as_slice(), &keys).await.is_err());
    }
}
