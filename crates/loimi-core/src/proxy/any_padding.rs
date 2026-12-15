//! AnyTLS v2 padding, following anytls-go padding.go and Session.writeConn.
use md5::{Digest, Md5};
use std::io;

const DEFAULT: &[u8] = b"stop=8
0=30-30
1=100-400
2=400-500,c,500-1000,c,500-1000,c,500-1000,c,500-1000
3=9-9,500-1000
4=500-1000
5=500-1000
6=500-1000
7=500-1000";

const HEADER: usize = 7;
const MAX_PACKETS: usize = 64;
const MAX_RECORDS: usize = 16;

#[derive(Clone)]
pub(super) struct Scheme {
    digest: String,
    rules: Vec<Vec<Step>>,
}

#[derive(Clone, Copy)]
enum Step {
    Check,
    Range(u16, u16),
}

impl Default for Scheme {
    fn default() -> Self {
        Self::parse(DEFAULT).expect("built-in AnyTLS scheme")
    }
}

fn number(text: &str) -> Option<u16> {
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

// Rejection sampling matches the upstream half-open random range.
fn sample(lo: u16, hi: u16) -> io::Result<u16> {
    if lo == hi {
        return Ok(lo);
    }
    let span = hi - lo;
    let threshold = span.wrapping_neg() % span;
    loop {
        let mut bytes = [0; 2];
        // SAFETY: bytes is writable for the requested two bytes.
        let n = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if n != 2 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let x = u16::from_ne_bytes(bytes);
        if x >= threshold {
            return Ok(lo + x % span);
        }
    }
}

impl Scheme {
    pub(super) fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() > 4096 {
            return None;
        }
        let text = std::str::from_utf8(raw).ok()?;
        let mut stop = None;
        let mut rules = Vec::<Vec<Step>>::new();
        let mut total = 0;
        for line in text.lines() {
            let (key, value) = line.split_once('=')?;
            if key == "stop" {
                if stop.replace(number(value)? as usize).is_some() {
                    return None;
                }
                continue;
            }
            let index = number(key)? as usize;
            if index >= MAX_PACKETS {
                return None;
            }
            if index >= rules.len() {
                rules.resize_with(index + 1, Vec::new);
            }
            let rule = &mut rules[index];
            if !rule.is_empty() {
                return None;
            }
            let mut budget = 0;
            let mut records = 0;
            for part in value.split(',') {
                if part == "c" {
                    if !matches!(rule.last(), Some(Step::Range(..))) {
                        return None;
                    }
                    rule.push(Step::Check);
                    continue;
                }
                let (a, b) = part.split_once('-')?;
                let (a, b) = (number(a)?, number(b)?);
                let (lo, hi) = (a.min(b), a.max(b));
                records += 1;
                budget += usize::from(hi) + HEADER;
                if lo == 0
                    || records > MAX_RECORDS
                    || budget > 32768
                    || usize::from(hi) + HEADER > 16384
                    || (index == 0 && (records != 1 || hi > 1024))
                {
                    return None;
                }
                rule.push(Step::Range(lo, hi));
            }
            if matches!(rule.last(), Some(Step::Check)) {
                return None;
            }
            total += budget;
        }
        let stop = stop?;
        if stop > MAX_PACKETS || rules.len() > stop || total > 131072 {
            return None;
        }
        // MD5 is the protocol identifier for the original bytes.
        Some(Self {
            digest: format!("{:032x}", u128::from_be_bytes(Md5::digest(raw).into())),
            rules,
        })
    }
    pub(super) fn md5(&self) -> &str {
        &self.digest
    }
    pub(super) fn auth_len(&self) -> io::Result<u16> {
        match self.rules.first().and_then(|r| r.first()) {
            Some(&Step::Range(lo, hi)) => sample(lo, hi),
            _ => Ok(0),
        }
    }
    pub(super) fn records(&self, packet: u32, mut data: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        let Some(steps) = self.rules.get(packet as usize).filter(|_| packet != 0) else {
            return Ok(vec![data.to_vec()]);
        };
        let mut result = Vec::new();
        for &step in steps {
            let Step::Range(lo, hi) = step else {
                if data.is_empty() {
                    break;
                }
                continue;
            };
            let size = usize::from(sample(lo, hi)?);
            let (payload, rest) = data.split_at(size.min(data.len()));
            data = rest;
            // A standalone Waste uses size as its body length. An appended
            // Waste must fit its header and at least one byte into the gap.
            let padding = if payload.is_empty() {
                size
            } else {
                size.saturating_sub(payload.len() + HEADER)
            };
            let mut record = payload.to_vec();
            if padding > 0 {
                record.extend([0; 5]);
                record.extend((padding as u16).to_be_bytes());
                record.resize(record.len() + padding, 0);
            }
            result.push(record);
        }
        if !data.is_empty() || result.is_empty() {
            result.push(data.to_vec());
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn official_default() {
        let scheme = Scheme::default();
        assert_eq!(scheme.md5(), "75cff2ad89aadf5e257059ee571ebe11");
        assert_eq!(scheme.auth_len().unwrap(), 30);
        let chunks = scheme.records(2, b"request").unwrap();
        assert_eq!(chunks.len(), 1);
        assert!((400..500).contains(&chunks[0].len()));
        assert_eq!(scheme.records(8, b"next").unwrap(), [b"next"]);
    }
    #[test]
    fn splitting_and_tail() {
        let scheme = Scheme::parse(b"stop=5\n1=3-3,c,9-9\n2=3-3,9-9\n3=9-9").unwrap();
        assert_eq!(scheme.auth_len().unwrap(), 0);
        assert_eq!(scheme.records(1, b"abc").unwrap(), [b"abc"]);
        assert_eq!(
            scheme.records(1, b"abcd").unwrap(),
            [b"abc".to_vec(), vec![100, 0, 0, 0, 0, 0, 0, 1, 0]]
        );
        assert_eq!(
            scheme.records(2, b"abc").unwrap()[1],
            [0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(scheme.records(3, b"ab").unwrap(), [b"ab"]);
        assert_eq!(
            scheme.records(3, b"0123456789").unwrap(),
            [b"012345678".to_vec(), vec![57]]
        );
        assert_eq!(scheme.records(4, b"x").unwrap(), [b"x"]);
    }
    #[test]
    fn reject_excessive_or_invalid() {
        for rule in [
            "",
            "stop=65",
            "stop=1\nstop=1",
            "stop=2\n1=0-1",
            "stop=2\n1=1-1\n1=1-1",
            "stop=2\n1=c,1-1",
            "stop=1\n0=1-1,1-1",
            "stop=1\n0=1025-1025",
            "stop=2\n1=16000-16000,16000-16000,8000-8000",
        ] {
            assert!(Scheme::parse(rule.as_bytes()).is_none(), "{rule}");
        }
        assert!(Scheme::parse(&[b'x'; 4097]).is_none());
    }
}
