//! One replay filter per client UDP association. Only record authenticated packets.
use std::collections::HashMap;

const MAX_SERVERS: usize = 8;

#[derive(Default)]
pub(super) struct Replay {
    servers: HashMap<u64, Window>,
}

#[derive(Default)]
struct Window {
    highest: u64,
    // Bit n records highest - n, including packet zero.
    seen: u128,
}

impl Replay {
    pub(super) fn accept(&mut self, server: u64, packet: u64) -> bool {
        // Eviction would let old packets recreate a forgotten session.
        if self.servers.len() >= MAX_SERVERS && !self.servers.contains_key(&server) {
            return false;
        }
        let window = self.servers.entry(server).or_default();
        if packet > window.highest {
            let advance = packet - window.highest;
            window.seen = if advance >= u64::from(u128::BITS) {
                0
            } else {
                window.seen << advance
            };
            window.highest = packet;
        }
        let age = window.highest - packet;
        if age >= u64::from(u128::BITS) {
            return false;
        }
        let bit = 1u128 << age;
        if window.seen & bit != 0 {
            return false;
        }
        window.seen |= bit;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reordered_packets_are_accepted_once_per_server() {
        let mut replay = Replay::default();
        for packet in [0, 5, 3, 4, 1, 2, 6] {
            for server in [0, u64::MAX] {
                assert!(replay.accept(server, packet));
                assert!(!replay.accept(server, packet));
            }
        }
        assert!(!replay.accept(0, 0));
    }

    #[test]
    fn window_edges_and_large_jumps_do_not_wrap() {
        let mut replay = Replay::default();
        assert!(replay.accept(1, 128));
        assert!(replay.accept(1, 1));
        assert!(!replay.accept(1, 0));
        assert!(replay.accept(1, 255));
        assert!(!replay.accept(1, 128));
        assert!(replay.accept(1, u64::MAX));
        assert!(replay.accept(1, u64::MAX - 127));
        assert!(!replay.accept(1, u64::MAX - 128));
        assert!(!replay.accept(1, 0));
    }

    #[test]
    fn full_table_keeps_every_session_history() {
        let mut replay = Replay::default();
        for server in 0..MAX_SERVERS as u64 {
            assert!(replay.accept(server, 42));
        }
        for packet in [0, 1, u64::MAX] {
            assert!(!replay.accept(u64::MAX, packet));
        }
        for server in 0..MAX_SERVERS as u64 {
            assert!(!replay.accept(server, 42));
            assert!(replay.accept(server, 43));
        }
    }
}
