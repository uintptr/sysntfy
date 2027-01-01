//! Tells the compiler the commit that the program is built from, for `backend::VERSION`.

use std::process::Command;

fn git_commit() -> Option<String> {
    let output = Command::new("git")
        .args(["describe", "--always", "--dirty", "--exclude", "*"])
        .output()
        .ok()?;
    let commit = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| commit.trim().to_owned())
}

fn main() {
    // The source code can also be used without git.
    let commit = git_commit().unwrap_or_else(|| "unknown".to_owned());
    println!("cargo::rustc-env=GIT_COMMIT={commit}");
    // Cargo runs this again if one of these changes. Git adds a line to the first one for every
    // commit, and the others decide whether there are changes that are not committed.
    for path in [".git/logs/HEAD", "Cargo.toml", "assets", "src"] {
        println!("cargo::rerun-if-changed={path}");
    }
}
