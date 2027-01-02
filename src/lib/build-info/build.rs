//! Tells the compiler the commit that a program is built from, for its `VERSION`.

use std::{env, path::Path, process::Command};

fn git(arguments: &[&str]) -> Option<String> {
    let output = Command::new("git").args(arguments).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| text.trim().to_owned())
}

fn main() {
    // In a container without git, the CI says it. The source code can also be used without.
    let commit = env::var("GIT_COMMIT")
        .ok()
        .or_else(|| git(&["describe", "--always", "--dirty", "--exclude", "*"]))
        .unwrap_or_else(|| "unknown".to_owned());
    println!("cargo::rustc-env=GIT_COMMIT={commit}");
    println!("cargo::rerun-if-env-changed=GIT_COMMIT");
    // Cargo runs this again if one of these changes. Git adds a line to the first one for every
    // commit, and the others decide whether there are changes that are not committed.
    let commits = git(&["rev-parse", "--git-path", "logs/HEAD"]);
    let top = git(&["rev-parse", "--show-toplevel"]);
    let sources = top
        .iter()
        .flat_map(|top| ["Cargo.toml", "assets", "src"].map(|name| format!("{top}/{name}")));
    for path in commits.into_iter().chain(sources) {
        // Cargo would always run this again for a file that does not exist.
        if Path::new(&path).exists() {
            println!("cargo::rerun-if-changed={path}");
        }
    }
}
