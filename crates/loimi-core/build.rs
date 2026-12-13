use std::{env, path::PathBuf, process::Command};

fn main() {
    const SOURCE: &str = "../../bpf/ownct/ownct.bpf.c";
    println!("cargo:rerun-if-changed={SOURCE}");
    println!("cargo:rerun-if-env-changed=CLANG");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("ownct.bpf.o");
    let clang = env::var_os("CLANG").unwrap_or_else(|| "clang".into());
    let triple = Command::new("cc")
        .arg("-dumpmachine")
        .output()
        .expect("cc required to build ownct");
    assert!(triple.status.success(), "cc -dumpmachine failed");
    let machine = String::from_utf8(triple.stdout).unwrap();
    let status = Command::new(clang)
        .args(["-O2", "-g", "-Wall", "-Werror", "-target", "bpf"])
        .arg(format!("-I/usr/include/{}", machine.trim()))
        .args(["-c", SOURCE, "-o"])
        .arg(output)
        .status()
        .expect("cannot execute clang");
    assert!(status.success(), "failed to compile ownct BPF program");
}
