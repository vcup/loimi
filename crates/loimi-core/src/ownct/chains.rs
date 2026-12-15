use super::*;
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
    fn id(&self) -> Option<u32> {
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
) -> io::Result<(TcxChain, u64)> {
    // Aya exposes program IDs but omits link IDs. Match both reads by revision.
    let (rev, programs) =
        SchedClassifier::query_tcx(index, [Ingress, Egress][d]).map_err(io::Error::other)?;
    let mut ids = vec![0u32; programs.len()];
    let mut links = ids.clone();
    if !ids.is_empty() {
        let (revision, count) = query_ids(index, d, &mut ids, &mut links)?;
        if revision != rev || count != ids.len() {
            return Err(conflict());
        }
    }
    let entries = programs
        .into_iter()
        .zip(links)
        .map(|(p, link_id)| Entry {
            program_id: p.id(),
            link_id,
            name: p.name_as_str().unwrap_or_default().into(),
            owned: reg.iter().any(|((scope, i, _), pair)| {
                scope == ns
                    && *i == index
                    && pair.links[d].id() == Some(link_id)
                    && pair.ids[d] == p.id()
            }),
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
            let (chain, _) = snapshot(&reg, &ns, &wan, index, d)?;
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
    let (chain, mut rev) = snapshot(&reg, &ns, wan, index, d)?;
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
        let (actual, after) = snapshot(&reg, &ns, wan, index, d)?;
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
