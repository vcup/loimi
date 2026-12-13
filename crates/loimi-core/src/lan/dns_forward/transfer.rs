use super::super::{DnsForwarder, OPT_RECORD_LEN, tcp_message, validate_query};
use super::Zones;
use std::{
    io::{self, Write},
    net::IpAddr,
};

impl Zones {
    pub(in crate::lan::dns_forward) fn transfer(
        &self,
        peer: IpAddr,
        query: &[u8],
        out: &mut dyn Write,
    ) -> io::Result<bool> {
        let Ok(question) = validate_query(query) else {
            return Ok(false);
        };
        if question.record_type != 252
            || question.class != 1
            || super::super::privacy::sanitize(query).is_err()
        {
            return Ok(false);
        }
        let apex: Vec<_> = question
            .labels
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        let Some(zone) = self
            .0
            .get(&apex)
            .and_then(|views| views.select(Some(peer)))
            .filter(|z| z.allow_transfer.contains(&peer))
        else {
            return Ok(false);
        };
        let mut header = DnsForwarder::local_reply(query, 0, Some(&question), "AXFR");
        header[2] |= 4;
        header[3] &= !0x80;
        let opt = header.split_off(header.len() - usize::from(header[11]) * OPT_RECORD_LEN);
        let mut frame = header.clone();
        let mut count = 0u16;
        let flush = |frame: &mut Vec<u8>, count: u16, out: &mut dyn Write| {
            frame[6..8].copy_from_slice(&count.to_be_bytes());
            frame.extend_from_slice(&opt);
            out.write_all(&tcp_message(frame))
        };
        // Only static nodes share this serial. Never consult live lease registrations.
        let records = zone
            .nodes
            .values()
            .flatten()
            .filter(|r| r.kind != 6)
            .map(|r| &r.wire);
        for wire in std::iter::once(&zone.soa).chain(records).chain([&zone.soa]) {
            if frame.len() + wire.len() + opt.len() > u16::MAX as usize {
                flush(&mut frame, count, out)?;
                frame.clone_from(&header);
                count = 0;
            }
            frame.extend_from_slice(wire);
            count += 1;
        }
        flush(&mut frame, count, out)?;
        Ok(true)
    }
}
