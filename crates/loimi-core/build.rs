use std::{env, fs, path::PathBuf, process::Command};

// Only use the local distribution archive for the exact compiler it shipped with.
fn configure_sources(cargo: &mut Command, out: &std::path::Path) {
    const ROOT: &str = "__CARGO_TESTS_ONLY_SRC_ROOT";
    const ARCHIVE: &str = "../../artifacts/probe-toolchain/rust-src-1.100.1.tar.xz";
    const SHA256: &str = "7fa2b6310c255785f6567c5745b38a7c75070703f777d0c8c53a867019b31128";
    if env::var_os(ROOT).is_some() {
        return;
    }
    let rustc = env::var_os("RUSTC").unwrap();
    let sysroot = Command::new(&rustc)
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    assert!(sysroot.status.success());
    let lock = PathBuf::from(String::from_utf8(sysroot.stdout).unwrap().trim())
        .join("lib/rustlib/src/rust/library/Cargo.lock");
    if lock.is_file() {
        return;
    }
    let version = Command::new(rustc).arg("-vV").output().unwrap();
    assert!(
        version.status.success()
            && String::from_utf8(version.stdout)
                .unwrap()
                .lines()
                .any(|line| line == "commit-hash: 20ddd01716a87c0fcf06ae4752d85a4abc15bcdf"),
        "install matching rust-src for this compiler"
    );
    println!("cargo:rerun-if-changed={ARCHIVE}");
    let archive = out.join("rust-src.tar.xz");
    fs::copy(ARCHIVE, &archive).expect("missing local rust-src archive; install matching rust-src");
    let digest = Command::new("sha256sum")
        .arg(&archive)
        .output()
        .expect("cannot run sha256sum");
    assert!(
        digest.status.success() && digest.stdout.starts_with(SHA256.as_bytes()),
        "rust-src archive checksum mismatch"
    );
    let src = out.join("rust-src-1.100.1");
    if src.exists() {
        fs::remove_dir_all(&src).unwrap();
    }
    assert!(
        Command::new("tar")
            .arg("-xJf")
            .arg(archive)
            .arg("-C")
            .arg(out)
            .status()
            .expect("cannot run tar")
            .success(),
        "cannot extract rust-src"
    );
    cargo.env(ROOT, src.join("rust-src/lib/rustlib/src/rust/library"));
}

fn main() {
    for name in ["ownct", "proxy"] {
        let project = format!("../../bpf/{name}");
        const TARGET: &str = "bpfel-unknown-none";
        for input in ["Cargo.toml", "Cargo.lock", "src"] {
            println!("cargo:rerun-if-changed={project}/{input}");
        }
        println!("cargo:rerun-if-env-changed=__CARGO_TESTS_ONLY_SRC_ROOT");

        // Keep the nested build off the parent Cargo target directory lock.
        let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
        let target_dir = out.join("ownct-target");
        let mut cargo = Command::new(env::var_os("CARGO").unwrap());
        configure_sources(&mut cargo, &out);
        let status = cargo
            .current_dir(project)
            .args(["build", "--locked", "--release", "--bin", name])
            .args(["-Z", "build-std=core", "--target", TARGET, "--target-dir"])
            .arg(&target_dir)
            .env("RUSTC_BOOTSTRAP", "1")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("RUSTC_WORKSPACE_WRAPPER")
            .status()
            .expect("cannot execute Cargo for ownct");
        assert!(
            status.success(),
            "{name} build failed; install matching rust-src and bpf-linker"
        );
        fs::copy(
            target_dir.join(TARGET).join(format!("release/{name}")),
            out.join(format!("{name}.bpf.o")),
        )
        .expect("cannot copy ownct BPF object");
    }
}
