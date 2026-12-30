//! Sets `GIT_COMMIT` for `--version`: the commit, with `-dirty` if what goes into the binary differs
//! from it. A build without a repository (container, Nix) passes it in the variable `GIT_COMMIT`.

use std::process::Command;

const INPUTS: [&str; 9] = [
    "build.rs",
    "src",
    "Cargo.toml",
    "Cargo.lock",
    "config.example.toml",
    "tauri.conf.json",
    "capabilities",
    "icons",
    "ui",
];

fn main() {
    tauri_build::build();

    println!("cargo::rerun-if-env-changed=GIT_COMMIT");
    for input in INPUTS {
        println!("cargo::rerun-if-changed={input}");
    }
    // Written at every commit, checkout and reset. Cargo runs this again on every build while a file
    // named here is missing, so the first commit, or a new repository, is noticed too.
    for file in ["HEAD", "logs/HEAD"] {
        let path = git(&["rev-parse", "--git-path", file]).unwrap_or_else(|| ".git".into());
        println!("cargo::rerun-if-changed={path}");
    }

    let commit = std::env::var("GIT_COMMIT")
        .ok()
        .filter(|c| !c.is_empty())
        .or_else(from_repository)
        .unwrap_or_else(|| "unknown".into());
    println!("cargo::rustc-env=GIT_COMMIT={commit}");
}

fn from_repository() -> Option<String> {
    let commit = git(&["rev-parse", "--short=12", "HEAD"])?;
    let mut status = vec!["status", "--porcelain", "--"];
    status.extend(INPUTS);
    let clean = git(&status)?.is_empty();
    Some(if clean {
        commit
    } else {
        format!("{commit}-dirty")
    })
}

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("--no-optional-locks")
        .args(args)
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| text.trim().to_owned())
}
