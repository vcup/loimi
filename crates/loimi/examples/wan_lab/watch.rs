use loimi::state::private_dir;
use loimi_core::Error;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

fn tick(
    request: &mut Value,
    route: impl Fn(Value) -> Result<Value, String>,
    collect: impl FnOnce(Value) -> Result<Value, String>,
) -> Result<Value, String> {
    let expected = request["confirm"].clone();
    let mut plan = request.clone();
    plan.as_object_mut()
        .ok_or("invalid watch")?
        .remove("confirm");
    plan["op"] = json!("preview");
    if request["op"] != "apply" || expected != route(plan.clone())? {
        return Err("route observation changed".into());
    }
    let links = plan["policy"]["links"]
        .as_array()
        .ok_or("quota links required")?;
    let mut lines = Vec::new();
    for (idx, link) in links.iter().enumerate() {
        let mut line = link["quota"].clone();
        line.as_object_mut()
            .ok_or("quota binding required")?
            .insert("interface".into(), plan["interfaces"][idx].clone());
        line["expected_generation"] =
            json!(link["generation"].as_u64().ok_or("generation required")?);
        lines.push(line);
    }
    let batch = collect(json!({"op":"collect_batch","lines":lines}))?;
    for (i, link) in links.iter().enumerate() {
        if batch["lines"][i]["generation"] != link["generation"] {
            return Err("device generation changed".into());
        }
    }
    plan["policy"]["quota_at"] = batch["at"].clone();
    let next = route(plan.clone())?;
    for field in ["namespace", "interfaces", "current_rules", "current_routes"] {
        if next[field] != expected[field] {
            return Err("route changed during sampling".into());
        }
    }
    request["policy"] = plan["policy"].clone();
    request["confirm"] = next;
    let decision = route(request.clone())?;
    request["confirm"] = route(plan)?;
    Ok(json!({"decision":decision,"samples":batch}))
}

async fn acquire(dir: &Path) -> Result<(std::fs::File, std::path::PathBuf), Error> {
    for attempt in 0..=10 {
        match private_dir(dir) {
            Ok(lock) => return Ok(lock),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && attempt < 10 => {
                tokio::time::sleep(Duration::from_millis(50)).await
            }
            Err(_) => break,
        }
    }
    Err(Error::new("watch", "private directory busy or unavailable"))
}

// Abstract sockets are scoped to the network namespace and released on exit.
fn claim(req: &Value) -> Result<std::os::unix::net::UnixDatagram, Error> {
    use std::os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixDatagram},
    };
    let invalid = || Error::new("watch", "invalid route instance or target");
    let instance = match req.get("instance") {
        None => 0,
        Some(v) => u8::try_from(v.as_u64().ok_or_else(invalid)?).map_err(|_| invalid())?,
    };
    let target = req["policy"]["target"]
        .as_str()
        .ok_or_else(invalid)?
        .parse::<std::net::IpAddr>()
        .map_err(|_| invalid())?;
    let family = if target.is_ipv4() { 4 } else { 6 };
    let name = format!("loimi-watch-{family}-{instance}");
    let addr = SocketAddr::from_abstract_name(name.as_bytes()).map_err(|_| invalid())?;
    UnixDatagram::bind_addr(&addr).map_err(|e| {
        Error::new(
            "watch",
            if e.kind() == std::io::ErrorKind::AddrInUse {
                "route watcher already active"
            } else {
                "watch lock unavailable"
            },
        )
    })
}

#[test]
fn claim_is_scoped_and_released() {
    let mut req = json!({"policy":{"target":"192.0.2.1"},"instance":251});
    let owner = claim(&req).unwrap();
    req["policy"]["target"] = json!("192.0.2.2");
    assert!(claim(&req).is_err());
    req["instance"] = json!(250);
    let _other = claim(&req).unwrap();
    req["instance"] = json!(251);
    req["policy"]["target"] = json!("2001:db8::1");
    let _v6 = claim(&req).unwrap();
    drop(owner);
    req["policy"]["target"] = json!("192.0.2.1");
    assert!(claim(&req).is_ok());
}

#[tokio::main(flavor = "current_thread")]
pub async fn run(dir: &Path, seconds: u64, mut req: Value) -> Result<(), Error> {
    let _owner = claim(&req)?;
    loop {
        let result = {
            let (_lock, path) = acquire(dir).await?;
            tick(
                &mut req,
                |q| crate::wan::route(q, &path),
                |q| loimi::quota::run(q, &path),
            )
            .map_err(|e| Error::new("watch", e))?
        };
        crate::emit(&result)?;
        tokio::select! {_ = tokio::time::sleep(Duration::from_secs(seconds))=>{}, _=tokio::signal::ctrl_c()=>return Ok(())}
    }
}
#[tokio::test]
async fn transient_reader_releases_lock() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let (guard, _) = private_dir(&state).unwrap();
    let release = async move {
        tokio::time::sleep(Duration::from_millis(5)).await;
        drop(guard)
    };
    let (_, locked) = tokio::join!(release, acquire(&state));
    assert!(locked.is_ok());
}
#[test]
fn stops_on_replacement_and_recalculates_each_period() {
    let mut req = json!({"op":"apply","interfaces":["net0"],"policy":{"links":[{"quota":{"sim":1,"outlet":1,"group":1},"generation":1}],"quota_at":1},"confirm":{"policy":{"quota_at":1}}});
    let route = |v: Value| -> Result<Value, String> {
        let at = &v["policy"]["quota_at"];
        if v["op"] == "preview" {
            Ok(json!({"policy":{"quota_at":at}}))
        } else {
            Ok(json!(if at == 2 { "deny" } else { "select" }))
        }
    };
    for (at, expected) in [(2, "deny"), (2678401, "select")] {
        let x = tick(&mut req, route, |q| {
            assert_eq!(q["lines"][0]["interface"], "net0");
            assert_eq!(q["lines"][0]["expected_generation"], 1);
            Ok(json!({"at":at,"lines":[{"generation":1}]}))
        })
        .unwrap();
        assert_eq!(x["decision"], expected);
    }
    let fail = tick(&mut req, route, |_| {
        Ok(json!({"at":2678402,"lines":[{"generation":2}]}))
    });
    assert_eq!(fail.unwrap_err(), "device generation changed");
}
