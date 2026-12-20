//! `whosgot version` prints the commit. Release builds and Nix set `WHOSGOT_COMMIT`; a crate
//! from crates.io carries the commit in the file `cargo publish` adds to it.

fn main() {
    println!("cargo:rerun-if-env-changed=WHOSGOT_COMMIT");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("WHOSGOT_COMMIT").is_some() {
        return;
    }
    let Ok(info) = std::fs::read_to_string(".cargo_vcs_info.json") else {
        return;
    };
    let sha = info
        .split_once("\"sha1\"")
        .and_then(|(_, rest)| rest.split('"').nth(1));
    if let Some(sha) = sha.filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit())) {
        println!("cargo:rustc-env=WHOSGOT_COMMIT={sha}");
    }
}
