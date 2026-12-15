//! EG-05: atomic first selection, scoped to an issuer and an opaque key.
//! Returned bindings are snapshots. Expiration never closes an existing channel.
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ttl {
    Fixed(Duration),
    Idle(Duration),
}

/// The issuer is supplied by the trusted caller. Scope canonically identifies
/// the transport, family and destination constraints agreed with that issuer.
#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub issuer: &'a str,
    pub key: &'a [u8],
    pub scope: &'a [u8],
    pub ttl: Ttl,
    /// Only explicit, revision-checked requests may replace live or invalid entries.
    pub expected_revision: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Choice {
    pub node: String,
    pub path_revision: u64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Binding {
    pub choice: Choice,
    pub revision: u64,
    pub expires: Instant,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidInput,
    AffinityConflict,
    Unavailable,
    Capacity,
    RevisionConflict,
    Exhausted,
}

struct Entry {
    scope: Vec<u8>,
    ttl: Ttl,
    binding: Binding,
    invalid: bool,
}
#[derive(Default)]
struct State {
    entries: HashMap<(String, Vec<u8>), Entry>,
    revision: u64,
}
pub struct Affinity {
    capacity: usize,
    state: Mutex<State>,
}

impl Affinity {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            state: Mutex::default(),
        }
    }

    /// Candidates must be the complete ranked list of currently eligible paths.
    /// Ranking changes alone never move an existing binding.
    pub fn bind(&self, request: Request<'_>, candidates: &[Choice]) -> Result<Binding, Error> {
        let mut state = self.state.lock().map_err(|_| Error::Unavailable)?;
        state.bind(self.capacity, request, candidates, Instant::now())
    }
}

impl State {
    fn bind(
        &mut self,
        capacity: usize,
        request: Request<'_>,
        candidates: &[Choice],
        now: Instant,
    ) -> Result<Binding, Error> {
        let Request {
            issuer,
            key,
            scope,
            ttl,
            expected_revision,
        } = request;
        let duration = match ttl {
            Ttl::Fixed(d) | Ttl::Idle(d) => d,
        };
        if duration.is_zero()
            || [issuer.len(), key.len(), scope.len()]
                .iter()
                .any(|n| !(1..=1024).contains(n))
        {
            return Err(Error::InvalidInput);
        }
        let expires = now.checked_add(duration).ok_or(Error::InvalidInput)?;
        let id = (issuer.to_owned(), key.to_vec());
        let current = self
            .entries
            .get_mut(&id)
            .filter(|e| e.binding.expires > now);
        if let Some(entry) = current {
            if entry.scope != scope || entry.ttl != ttl {
                return Err(Error::AffinityConflict);
            }
            if let Some(expected) = expected_revision {
                if expected != entry.binding.revision {
                    return Err(Error::RevisionConflict);
                }
            } else {
                if entry.invalid || !candidates.contains(&entry.binding.choice) {
                    entry.invalid = true;
                    return Err(Error::Unavailable);
                }
                if matches!(ttl, Ttl::Idle(_)) {
                    entry.binding.expires = expires;
                }
                return Ok(entry.binding.clone());
            }
        } else {
            if expected_revision.is_some() {
                return Err(Error::RevisionConflict);
            }
            if self.entries.len() >= capacity {
                self.entries.retain(|_, e| e.binding.expires > now);
            }
            if self.entries.len() >= capacity {
                return Err(Error::Capacity);
            }
        }
        let choice = candidates.first().ok_or(Error::Unavailable)?;
        if !(1..=1024).contains(&choice.node.len()) {
            return Err(Error::InvalidInput);
        }
        self.revision = self.revision.checked_add(1).ok_or(Error::Exhausted)?;
        let binding = Binding {
            choice: choice.clone(),
            revision: self.revision,
            expires,
        };
        self.entries.insert(
            id,
            Entry {
                scope: scope.to_vec(),
                ttl,
                binding: binding.clone(),
                invalid: false,
            },
        );
        Ok(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    fn request() -> Request<'static> {
        Request {
            issuer: "P",
            key: b"opaque",
            scope: b"tcp/v4/all",
            ttl: Ttl::Fixed(Duration::from_secs(10)),
            expected_revision: None,
        }
    }
    fn nodes() -> [Choice; 2] {
        ["a", "b"].map(|name| Choice {
            node: name.into(),
            path_revision: 1,
        })
    }
    #[test]
    fn concurrent_first_bind_and_issuer_isolation() {
        let table = Affinity::new(2);
        let gate = Barrier::new(2);
        let [a, b] = nodes();
        let bind = |choices: [Choice; 2]| {
            gate.wait();
            table.bind(request(), &choices).unwrap()
        };
        let first = std::thread::scope(|scope| {
            let other = scope.spawn(|| bind([b.clone(), a.clone()]));
            let first = bind([a.clone(), b.clone()]);
            assert_eq!(first, other.join().unwrap());
            first
        });
        let opposite = if first.choice == a { b } else { a };
        let other = table
            .bind(
                Request {
                    issuer: "Q",
                    ..request()
                },
                std::slice::from_ref(&opposite),
            )
            .unwrap();
        assert_eq!(other.choice, opposite);
        assert_ne!(other.revision, first.revision);
    }
    #[test]
    fn ttl_only_affects_future_selections() {
        let now = Instant::now();
        for idle in [false, true] {
            let mut state = State::default();
            let mut req = request();
            if idle {
                req.ttl = Ttl::Idle(Duration::from_secs(10));
            }
            let bind = |s: &mut State, sec, nodes: &[Choice]| {
                s.bind(1, req, nodes, now + Duration::from_secs(sec))
                    .unwrap()
            };
            let old = bind(&mut state, 0, &nodes());
            let hit = bind(&mut state, 5, &nodes());
            assert_eq!(old.revision, hit.revision);
            let deadline = if idle { 15 } else { 10 };
            assert_eq!(hit.expires, now + Duration::from_secs(deadline));
            let new = bind(&mut state, deadline, &nodes()[1..]);
            assert_eq!(new.choice.node, "b");
            assert_eq!(old.choice.node, "a");
            assert_ne!(new.revision, old.revision);
            assert_eq!(
                state.bind(
                    1,
                    Request {
                        expected_revision: Some(old.revision),
                        ..req
                    },
                    &nodes(),
                    new.expires
                ),
                Err(Error::RevisionConflict)
            );
        }
    }
    #[test]
    fn invalidation_and_explicit_rebind() {
        let table = Affinity::new(1);
        let req = request();
        let old = table.bind(req, &nodes()).unwrap();
        assert_eq!(
            table.bind(
                Request {
                    scope: b"udp",
                    ..req
                },
                &nodes()
            ),
            Err(Error::AffinityConflict)
        );
        assert_eq!(
            table.bind(Request { issuer: "Q", ..req }, &nodes()),
            Err(Error::Capacity)
        );
        let mut changed = nodes();
        changed[0].path_revision += 1;
        assert_eq!(table.bind(req, &changed), Err(Error::Unavailable));
        assert_eq!(table.bind(req, &nodes()), Err(Error::Unavailable));
        let rebind = Request {
            expected_revision: Some(old.revision),
            ..req
        };
        let new = table.bind(rebind, &changed[1..]).unwrap();
        assert_eq!(new.choice, changed[1]);
        assert_eq!(table.bind(rebind, &changed), Err(Error::RevisionConflict));
        assert_eq!(table.bind(req, &changed).unwrap(), new);
    }
}
