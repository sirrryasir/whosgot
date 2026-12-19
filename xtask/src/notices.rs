//! `cargo xtask notices` prints the licences of everything the release binaries contain.
//! MIT, BSD, ISC and Unicode-3.0 all ask for their notice in copies of the binary.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;

const HEADER: &str = "\
Licences of the software in the whosgot binaries
================================================

whosgot itself is licensed under MIT (LICENSE).
Its binaries contain the Rust standard library and the crates listed here. The list covers
every platform, so it can name crates that your binary does not have.

The Rust standard library is used under Apache-2.0. Its copyright information is at
https://github.com/rust-lang/rust/blob/main/COPYRIGHT

Where a crate offers a choice that includes Apache-2.0 and its package has no licence file,
it is used under Apache-2.0. The text is at the end of this file.

The source code of each crate, including option-ext (MPL-2.0), is at the link next to it.
";

const APACHE: &str = include_str!("../Apache-2.0.txt");

/// The linux-musl binaries are linked with musl statically.
const MUSL: &str = "\
Copyright © 2005-2020 Rich Felker, et al.

Permission is hereby granted, free of charge, to any person obtaining
a copy of this software and associated documentation files (the
\"Software\"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to
the following conditions:

The above copyright notice and this permission notice shall be
included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT,
TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.";

pub fn notices() -> Result<String, Box<dyn Error>> {
    // `cargo tree` knows which crates end up in the binary, `cargo metadata` where they are.
    let tree = cargo(&[
        "tree", "--locked", "-p", "whosgot", "-e", "normal", "--target", "all", "--prefix", "none",
        "--format", "{p}",
    ])?;
    let used: BTreeSet<(&str, &str)> = tree
        .lines()
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            Some((words.next()?, words.next()?.strip_prefix('v')?))
        })
        .collect();
    let metadata: serde_json::Value =
        serde_json::from_str(&cargo(&["metadata", "--locked", "--format-version", "1"])?)?;

    let mut list = String::new();
    let mut texts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for package in metadata["packages"].as_array().ok_or("no packages")? {
        let field = |key: &str| package[key].as_str().unwrap_or_default();
        let (name, version) = (field("name"), field("version"));
        // Workspace crates have no source; the header covers them.
        if package["source"].is_null() || !used.contains(&(name, version)) {
            continue;
        }
        let licence = field("license");
        writeln!(
            list,
            "{name} {version}, {licence}, https://crates.io/crates/{name}/{version}"
        )?;
        let dir = Path::new(field("manifest_path"))
            .parent()
            .ok_or("no directory")?;
        let mut files = Vec::new();
        licence_files(dir, &mut files)?;
        if files.is_empty() && !licence.contains("Apache-2.0") {
            return Err(format!("{name} {version} ({licence}) has no licence file").into());
        }
        for text in files {
            texts
                .entry(text)
                .or_default()
                .insert(format!("{name} {version}"));
        }
    }
    if list.is_empty() {
        return Err("found no dependencies".into());
    }
    texts
        .entry(MUSL.to_string())
        .or_default()
        .insert("musl libc (linux-musl binaries)".to_string());

    let mut out = format!("{HEADER}\n{list}");
    for (text, users) in texts {
        let users: Vec<_> = users.into_iter().collect();
        write!(
            out,
            "\n{}\n{}\n\n{text}\n",
            "-".repeat(80),
            users.join(", ")
        )?;
    }
    write!(
        out,
        "\n{}\nApache License 2.0, for the Rust standard library and the crates above without a licence file\n\n{APACHE}\n",
        "-".repeat(80)
    )?;
    Ok(out)
}

/// Every licence file in a package, also in directories of bundled code.
fn licence_files(dir: &Path, found: &mut Vec<String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if entry.file_type()?.is_dir() {
            licence_files(&entry.path(), found)?;
        } else if [
            "license",
            "licence",
            "copying",
            "copyright",
            "notice",
            "unlicense",
        ]
        .iter()
        .any(|start| name.starts_with(start))
        {
            let text = String::from_utf8_lossy(&std::fs::read(entry.path())?).into_owned();
            // Line ends differ between packages; equal texts are printed once.
            let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
            found.push(lines.join("\n").trim_matches('\n').to_string());
        }
    }
    Ok(())
}

fn cargo(args: &[&str]) -> Result<String, Box<dyn Error>> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args(args)
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(".."))
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into());
    }
    Ok(String::from_utf8(output.stdout)?)
}

#[cfg(test)]
mod tests {
    #[test]
    fn notices_name_the_crates_and_their_copyright() {
        let out = super::notices().unwrap();
        // ring's fiat code has a licence file in a subdirectory; option-ext needs its source named;
        // windows-sys is for another platform. Test-only crates and our own are left out.
        assert!(out.contains("fiat-crypto authors"));
        assert!(out.contains("https://crates.io/crates/option-ext/"));
        assert!(out.contains("\nwindows-sys "));
        assert!(!out.contains("\ninsta "));
        assert!(!out.contains("\nwhosgot-core "));
    }
}
