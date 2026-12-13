use std::{env, fs, path::Path};

fn main() {
    let dist = Path::new("../../webui/dist");
    println!("cargo:rerun-if-changed={}", dist.display());
    let output = Path::new(&env::var_os("OUT_DIR").unwrap()).join("assets.rs");
    let index = dist.join("index.html");
    if !index.exists() && env::var("PROFILE").unwrap() == "debug" {
        fs::write(output, "&[]").unwrap();
        return;
    }
    let html = fs::read_to_string(&index).expect("Missing WebUI. Run make loimi-single");
    // Only publish flat assets linked by Trunk, never arbitrary files in dist.
    let mut assets = String::from("&[\n");
    let mut types = Vec::new();
    for name in std::iter::once("index.html").chain(
        html.split("href=\"/")
            .skip(1)
            .map(|s| s.split('"').next().unwrap()),
    ) {
        assert!(!name.contains(['/', '\\']) && !name.starts_with('.'));
        let mime = match name.rsplit_once('.').unwrap().1 {
            "html" => "text/html; charset=utf-8",
            "js" => "text/javascript",
            "css" => "text/css",
            "wasm" => "application/wasm",
            _ => panic!("Unsupported WebUI asset {name}"),
        };
        let path = dist.join(name);
        let meta = path
            .symlink_metadata()
            .unwrap_or_else(|e| panic!("{name}: {e}. Run make loimi-single"));
        assert!(meta.is_file() && meta.len() > 0, "Invalid asset {name}");
        types.push(mime);
        let url = format!("/{name}");
        let path = path.canonicalize().unwrap();
        assets.push_str(&format!("({url:?}, {mime:?}, include_bytes!({path:?})),\n"));
    }
    for required in ["text/javascript", "text/css", "application/wasm"] {
        assert!(
            types.contains(&required),
            "Missing {required}. Run make loimi-single"
        );
    }
    assets.push(']');
    fs::write(output, assets).unwrap();
}
