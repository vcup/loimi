use super::*;
use aya::programs::TcAttachType::{Egress, Ingress};
use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
#[derive(serde::Serialize)]
pub struct TcxChain {
    interface: String,
    direction: &'static str,
    revision: String,
    entries: Vec<Entry>,
}
#[derive(serde::Serialize)]
struct Entry {
    program_id: u32,
    link_id: u32,
    name: String,
    owned: bool,
}
pub(super) struct Attachment {
    prog: OwnedFd,
    link: Option<(OwnedFd, u32)>,
}
impl Attachment {
    pub(super) fn id(&self) -> Option<u32> {
        self.link.as_ref().map(|v| v.1)
    }
    pub(super) fn new(
        p: &SchedClassifier,
        index: u32,
        d: usize,
        order: TcxOrder,
    ) -> io::Result<Self> {
        let mut a = Self {
            prog: p
                .fd()
                .map_err(io::Error::other)?
                .as_fd()
                .try_clone_to_owned()?,
            link: None,
        };
        a.attach(index, d, None, matches!(order, TcxOrder::First), 0)?;
        Ok(a)
    }
    fn attach(
        &mut self,
        index: u32,
        d: usize,
        before: Option<u32>,
        first: bool,
        revision: u64,
    ) -> io::Result<()> {
        // Linux BPF_LINK_CREATE, tcx.relative_id and expected_revision.
        #[repr(C)]
        struct Create {
            prog: u32,
            index: u32,
            point: u32,
            flags: u32,
            id: u32,
            pad: u32,
            revision: u64,
        }
        let flags = if before.is_some() {
            8 | 32 | 8192
        } else if first {
            8
        } else {
            16
        };
        let mut attr = Create {
            prog: self.prog.as_raw_fd() as u32,
            index,
            point: 46 + d as u32,
            flags,
            id: before.unwrap_or_default(),
            pad: 0,
            revision,
        };
        let fd = unsafe { OwnedFd::from_raw_fd(bpf(28, &mut attr)?) };
        let mut info = [0u32; 3];
        #[repr(C)]
        struct Info {
            fd: u32,
            len: u32,
            ptr: u64,
        }
        bpf(
            15,
            &mut Info {
                fd: fd.as_raw_fd() as u32,
                len: 12,
                ptr: info.as_mut_ptr() as u64,
            },
        )?;
        self.link = Some((fd, info[1]));
        Ok(())
    }
    fn detach(&mut self) -> io::Result<()> {
        if let Some((fd, _)) = &self.link {
            bpf(34, &mut fd.as_raw_fd())?;
            self.link = None;
        }
        Ok(())
    }
}
fn bpf<T>(cmd: u32, attr: &mut T) -> io::Result<i32> {
    let n = unsafe { libc::syscall(libc::SYS_bpf, cmd, attr, std::mem::size_of::<T>()) };
    if n < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n as i32)
    }
}
fn conflict() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, "TCX chain changed")
}
fn query_ids(index: u32, d: usize, ids: &mut [u32], links: &mut [u32]) -> io::Result<(u64, usize)> {
    assert_eq!(ids.len(), links.len());
    #[repr(C)]
    struct Query {
        index: u32,
        point: u32,
        flags: u64,
        ids: u64,
        count: u32,
        pad: u32,
        prog_flags: u64,
        links: u64,
        link_flags: u64,
        revision: u64,
    }
    let mut q = Query {
        index,
        point: 46 + d as u32,
        flags: 0,
        ids: ids.as_mut_ptr() as u64,
        count: ids.len() as u32,
        pad: 0,
        prog_flags: 0,
        links: links.as_mut_ptr() as u64,
        link_flags: 0,
        revision: 0,
    };
    bpf(16, &mut q)?;
    Ok((q.revision, q.count as usize))
}

/// One direction's TCX hook as `BPF_PROG_QUERY` reports it: the revision and the
/// `(program ID, link ID)` pairs in chain order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChainQuery {
    pub(super) revision: u64,
    pub(super) entries: Vec<(u32, u32)>,
}

/// The kernel readback seam.
///
/// Ownership is decided from [`Readback::query`] alone. [`Readback::names`] is
/// best-effort display metadata: its failure or absence never changes an entry's
/// `owned` flag, which is why a host without `CAP_SYS_ADMIN` can still prove
/// ownership (program names are read through `bpf_prog_get_fd_by_id`, which
/// needs that capability).
pub(super) trait Readback {
    /// `BPF_PROG_QUERY` for one direction of one interface.
    fn query(&self, index: u32, d: usize) -> io::Result<ChainQuery>;

    /// Optional program names keyed by program ID. The default has none.
    fn names(&self, _index: u32, _d: usize) -> io::Result<BTreeMap<u32, String>> {
        Ok(BTreeMap::new())
    }
}

/// Production readback: `BPF_PROG_QUERY` only (needs `CAP_NET_ADMIN`, not
/// `CAP_SYS_ADMIN`).
pub(super) struct SystemReadback;

impl Readback for SystemReadback {
    fn query(&self, index: u32, d: usize) -> io::Result<ChainQuery> {
        // Linux TCX supports at most 63 programs per hook, so 64 slots are enough.
        let mut ids = [0; 64];
        let mut links = [0; 64];
        match query_ids(index, d, &mut ids, &mut links) {
            Ok((revision, count)) => Ok(ChainQuery {
                revision,
                entries: ids.into_iter().zip(links).take(count).collect(),
            }),
            // An empty hook is a successful readback with no entries. v6.6 reports
            // that as count=0; a kernel that answers ENOENT for a missing entry
            // says the same thing, and neither is a capability gap.
            Err(error) if error.raw_os_error() == Some(libc::ENOENT) => Ok(ChainQuery {
                // The kernel's revision for an empty hook is 1; a missing entry
                // and a hook created but never populated are the same observation.
                revision: 1,
                entries: Vec::new(),
            }),
            Err(error) => Err(error),
        }
    }

    fn names(&self, index: u32, d: usize) -> io::Result<BTreeMap<u32, String>> {
        // aya's query_tcx resolves each program through bpf_prog_get_fd_by_id,
        // which requires CAP_SYS_ADMIN. Any refusal here means names are simply
        // unknown; it must not fail the readback.
        let Ok((_, programs)) = SchedClassifier::query_tcx(index, [Ingress, Egress][d]) else {
            return Ok(BTreeMap::new());
        };
        Ok(programs
            .into_iter()
            .map(|program| {
                (
                    program.id(),
                    program.name_as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect())
    }
}
pub(crate) fn ingress_attached(lan: &str, program: u32, link: u32) -> io::Result<bool> {
    // Linux TCX supports at most 63 programs per hook. Never open foreign FDs.
    let mut ids = [0; 64];
    let mut links = [0; 64];
    let (_, count) = query_ids(interface(lan)?, 0, &mut ids, &mut links)?;
    Ok(ids
        .iter()
        .zip(links)
        .take(count)
        .any(|(&p, l)| p == program && l == link))
}
fn snapshot(
    reg: &Owners,
    ns: &str,
    wan: &str,
    index: u32,
    d: usize,
    rb: &dyn Readback,
) -> io::Result<(TcxChain, u64)> {
    snapshot_with(
        rb,
        ns,
        wan,
        index,
        d,
        reg.iter()
            .map(|((scope, i, _), pair)| (scope.clone(), *i, pair.links[d].id(), pair.ids[d])),
    )
}

/// [`snapshot`] with the registry flattened to the four facts ownership uses.
fn snapshot_with(
    rb: &dyn Readback,
    ns: &str,
    wan: &str,
    index: u32,
    d: usize,
    owners: impl IntoIterator<Item = (String, u32, Option<u32>, u32)>,
) -> io::Result<(TcxChain, u64)> {
    let owners: Vec<_> = owners.into_iter().collect();
    // Two `BPF_PROG_QUERY` reads must agree: a chain that changed while we looked
    // is a conflict even when the first read alone was self-consistent.
    let first = rb.query(index, d)?;
    let second = rb.query(index, d)?;
    if first != second {
        return Err(conflict());
    }
    check_chain_ids(&first.entries)?;
    let rev = first.revision;
    let names = rb.names(index, d).unwrap_or_default();
    let entries = first
        .entries
        .into_iter()
        .map(|(program_id, link_id)| Entry {
            program_id,
            link_id,
            // Display only. Ownership below never consults the name.
            name: names.get(&program_id).cloned().unwrap_or_default(),
            owned: owned_by(&owners, ns, index, program_id, link_id),
        })
        .collect();
    Ok((
        TcxChain {
            interface: wan.into(),
            direction: ["ingress", "egress"][d],
            revision: rev.to_string(),
            entries,
        },
        rev,
    ))
}

/// A single TCX hook cannot hold one link twice, and a program cannot be listed
/// twice on the same link. The same *program* on distinct links is legal and is
/// left alone.
fn check_chain_ids(entries: &[(u32, u32)]) -> io::Result<()> {
    let mut links = BTreeSet::new();
    let mut pairs = BTreeSet::new();
    for &(program, link) in entries {
        if (link != 0 && !links.insert(link)) || !pairs.insert((program, link)) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "duplicate TCX link id in readback",
            ));
        }
    }
    Ok(())
}

/// Ownership from the attachment registry: this namespace, this interface, and
/// exactly this pair of program and link IDs. A program name is never evidence.
fn owned_by(
    owners: &[(String, u32, Option<u32>, u32)],
    ns: &str,
    index: u32,
    program_id: u32,
    link_id: u32,
) -> bool {
    owners.iter().any(|(scope, i, link, program)| {
        scope == ns && *i == index && *link == Some(link_id) && *program == program_id
    })
}
pub fn tcx_chains() -> io::Result<Vec<TcxChain>> {
    let reg = owners()?;
    let ns = scope()?;
    let mut result = vec![];
    for item in std::fs::read_dir("/sys/class/net")? {
        let wan = item?
            .file_name()
            .into_string()
            .map_err(|_| io::Error::other("invalid interface"))?;
        let index = interface(&wan)?;
        for d in 0..2 {
            let (chain, _) = snapshot(&reg, &ns, &wan, index, d, &SystemReadback)?;
            if !chain.entries.is_empty() {
                result.push(chain)
            }
        }
    }
    result.sort_by_key(|c| c.interface.clone());
    Ok(result)
}
pub fn move_tcx(wan: &str, direction: &str, revision: &str, position: usize) -> io::Result<()> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid TCX move");
    let d = match direction {
        "ingress" => 0,
        "egress" => 1,
        _ => return Err(invalid()),
    };
    let mut reg = owners()?;
    let ns = scope()?;
    let index = interface(wan)?;
    let (chain, mut rev) = snapshot(&reg, &ns, wan, index, d, &SystemReadback)?;
    if chain.revision != revision {
        return Err(conflict());
    }
    let foreign: Vec<_> = chain
        .entries
        .iter()
        .filter(|e| !e.owned)
        .map(|e| e.link_id)
        .collect();
    if position > foreign.len() || foreign.contains(&0) {
        return Err(invalid());
    }
    let mut group = vec![];
    for (i, e) in chain.entries.iter().enumerate().filter(|(_, e)| e.owned) {
        let key = reg
            .iter()
            .find(|(_, p)| p.links[d].id() == Some(e.link_id))
            .ok_or_else(conflict)?
            .0
            .clone();
        group.push((key, i - group.len()));
    }
    if group.is_empty() {
        return Err(invalid());
    }
    if group.iter().all(|(_, gap)| *gap == position) {
        return Ok(());
    }
    let result = (|| {
        for (key, _) in &group {
            let link = &mut reg.get_mut(key).unwrap().links[d];
            link.detach()?;
            rev += 1;
            link.attach(index, d, foreign.get(position).copied(), false, rev)?;
            rev += 1;
        }
        let (actual, after) = snapshot(&reg, &ns, wan, index, d, &SystemReadback)?;
        if after != rev || !matches_order(&actual.entries, &foreign, position, group.len()) {
            return Err(conflict());
        }
        Ok(())
    })();
    if let Err(err) = result {
        let mut failed = false;
        for (key, gap) in group {
            let link = &mut reg.get_mut(&key).unwrap().links[d];
            if link.detach().is_err() {
                failed = true;
                continue;
            }
            if link
                .attach(index, d, foreign.get(gap).copied(), false, 0)
                .is_err()
            {
                failed = true;
                let _ = link.attach(index, d, None, false, 0);
            }
        }
        if failed {
            return Err(io::Error::other(format!("TCX rollback incomplete: {err}")));
        }
        if err.raw_os_error() == Some(libc::ESTALE) {
            return Err(conflict());
        }
        return Err(err);
    }
    Ok(())
}
fn matches_order(entries: &[Entry], foreign: &[u32], position: usize, count: usize) -> bool {
    entries.len() == foreign.len() + count
        && entries
            .iter()
            .filter(|e| !e.owned)
            .map(|e| e.link_id)
            .eq(foreign.iter().copied())
        && entries
            .iter()
            .enumerate()
            .all(|(i, e)| e.owned == (position..position + count).contains(&i))
}
#[test]
fn same_program_distinct_links() {
    let entry = |link_id, owned| Entry {
        program_id: 42,
        link_id,
        name: String::new(),
        owned,
    };
    for gap in 0..=2 {
        let mut entries = vec![entry(1, false), entry(2, false)];
        entries.splice(gap..gap, [entry(3, true), entry(4, true)]);
        assert!(matches_order(&entries, &[1, 2], gap, 2));
        assert!(!matches_order(&entries, &[2, 1], gap, 2));
        assert!(!matches_order(&entries, &[1, 2], (gap + 1) % 3, 2));
    }
}

/// A fake readback that answers each `query` call from a script, so a test can
/// change the answer between the two reads `snapshot` performs.
#[cfg(test)]
type ScriptedAnswers = Vec<(u64, Vec<(u32, u32)>)>;

#[cfg(test)]
struct Scripted {
    queries: std::cell::RefCell<ScriptedAnswers>,
    names: Option<BTreeMap<u32, String>>,
}

#[cfg(test)]
impl Scripted {
    fn new(queries: ScriptedAnswers) -> Self {
        Self {
            queries: std::cell::RefCell::new(queries),
            names: None,
        }
    }
}

#[cfg(test)]
impl Readback for Scripted {
    fn query(&self, _index: u32, _d: usize) -> io::Result<ChainQuery> {
        let (revision, entries) = self.queries.borrow_mut().remove(0);
        Ok(ChainQuery { revision, entries })
    }
    /// `None` means the names are refused, as a host without `CAP_SYS_ADMIN`
    /// answers; the trait default has no way to say that, so the fake overrides.
    fn names(&self, _index: u32, _d: usize) -> io::Result<BTreeMap<u32, String>> {
        match &self.names {
            Some(names) => Ok(names.clone()),
            None => Err(io::Error::from_raw_os_error(libc::EPERM)),
        }
    }
}

#[test]
fn snapshot_survives_a_refused_name_query_and_keeps_ownership_id_only() {
    let rb = Scripted::new(vec![
        (4, vec![(42, 1), (42, 2), (77, 3)]),
        (4, vec![(42, 1), (42, 2), (77, 3)]),
    ]);
    // The registry holds our pair on program 42 / link 2 only; links 1 and 3 are
    // foreign attachments, even though link 1 belongs to the same program.
    let owners = vec![("ns".to_owned(), 5, Some(2), 42)];
    let (chain, rev) = snapshot_with(&rb, "ns", "wan0", 5, 0, owners).unwrap();
    assert_eq!(rev, 4);
    assert_eq!(chain.revision, "4");
    assert_eq!(chain.interface, "wan0");
    assert_eq!(chain.direction, "ingress");
    assert_eq!(
        chain
            .entries
            .iter()
            .map(|e| (e.program_id, e.link_id, e.owned))
            .collect::<Vec<_>>(),
        vec![(42, 1, false), (42, 2, true), (77, 3, false)]
    );
    assert!(
        chain.entries.iter().all(|e| e.name.is_empty()),
        "a refused name query leaves names empty instead of failing the snapshot"
    );
}

#[test]
fn snapshot_uses_names_only_for_display() {
    let mut names = BTreeMap::new();
    names.insert(42, "ownct_forward".to_owned());
    let mut rb = Scripted::new(vec![(1, vec![(42, 1), (7, 2)]), (1, vec![(42, 1), (7, 2)])]);
    rb.names = Some(names);
    let (chain, _) = snapshot_with(&rb, "ns", "wan0", 5, 0, Vec::new()).unwrap();
    assert_eq!(chain.entries[0].name, "ownct_forward");
    assert_eq!(chain.entries[1].name, "");
    // An empty registry owns nothing, even beside a name that looks exactly like ours.
    assert!(chain.entries.iter().all(|e| !e.owned));
}

#[test]
fn snapshot_reports_a_chain_that_changed_between_reads_as_a_conflict() {
    for second in [(5, vec![(42, 1)]), (4, vec![(42, 2)]), (4, vec![(99, 1)])] {
        let rb = Scripted::new(vec![(4, vec![(42, 1)]), second]);
        let error = snapshot_with(&rb, "ns", "wan0", 5, 0, Vec::new())
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
    }
}

#[test]
fn snapshot_accepts_an_empty_chain_and_refuses_a_duplicate_link() {
    let empty = Scripted::new(vec![(1, vec![]), (1, vec![])]);
    let (chain, rev) = snapshot_with(&empty, "ns", "wan0", 5, 1, Vec::new()).unwrap();
    assert!(chain.entries.is_empty());
    assert_eq!(rev, 1);
    assert_eq!(chain.direction, "egress");

    // One link ID reported twice is a corrupt readback, not an ordering.
    let duplicated = Scripted::new(vec![
        (2, vec![(42, 9), (43, 9)]),
        (2, vec![(42, 9), (43, 9)]),
    ]);
    let error = snapshot_with(&duplicated, "ns", "wan0", 5, 0, Vec::new())
        .err()
        .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");

    // Same program on distinct links stays legal; the duplicate rule is per link.
    let distinct = Scripted::new(vec![
        (2, vec![(42, 9), (42, 10)]),
        (2, vec![(42, 9), (42, 10)]),
    ]);
    let (chain, _) = snapshot_with(&distinct, "ns", "wan0", 5, 0, Vec::new()).unwrap();
    assert_eq!(chain.entries.len(), 2);
}
