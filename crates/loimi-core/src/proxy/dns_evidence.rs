//! Bound outstanding questions for passive path health. Forwarding stays transparent.
use hickory_net::proto::op::{Message, MessageType, OpCode, Query};
use std::collections::VecDeque;
#[derive(Default)]
pub(super) struct Pending(VecDeque<(u16, OpCode, Query)>);
impl Pending {
    pub fn waiting(&self) -> bool {
        !self.0.is_empty()
    }
    pub fn sent(&mut self, packet: &[u8]) {
        let Ok(mut request) = Message::from_vec(packet) else {
            return;
        };
        if request.metadata.message_type != MessageType::Query || request.queries.len() != 1 {
            return;
        }
        let item = (
            request.metadata.id,
            request.metadata.op_code,
            request.queries.remove(0),
        );
        if self.0.contains(&item) {
            return;
        }
        if self.0.len() == 16 {
            self.0.pop_front();
        }
        self.0.push_back(item);
    }
    pub fn matched(&self, packet: &[u8]) -> bool {
        let Ok(reply) = Message::from_vec(packet) else {
            return false;
        };
        reply.metadata.message_type == MessageType::Response
            && self.0.iter().any(|(id, op, q)| {
                *id == reply.metadata.id
                    && *op == reply.metadata.op_code
                    && reply.queries.as_slice() == std::slice::from_ref(q)
            })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use hickory_net::proto::rr::{Name, RecordType};
    #[test]
    fn outstanding_only() {
        let mut p = Pending::default();
        p.sent(b"bad query");
        assert!(!p.waiting());
        let mut query = Message::query();
        query
            .queries
            .push(Query::query(Name::root(), RecordType::NS));
        for id in 0..17 {
            query.metadata.id = id;
            p.sent(&query.to_vec().unwrap());
        }
        assert!(!p.matched(&query.to_vec().unwrap()));
        assert!(!p.matched(b"bogus"));
        query.metadata.message_type = MessageType::Response;
        query.metadata.id = 0;
        assert!(!p.matched(&query.to_vec().unwrap()));
        query.metadata.id = 3;
        assert!(p.matched(&query.to_vec().unwrap()));
        query.queries[0] = Query::query(Name::root(), RecordType::A);
        assert!(!p.matched(&query.to_vec().unwrap()));
    }
}
