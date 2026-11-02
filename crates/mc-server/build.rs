//! Bakes the git commit and rustc version into the binary (`mcrs --version`, startup log,
//! crash reports). `MCRS_BUILD_COMMIT` overrides the commit (builds without .git).
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let git = manifest.join("../../.git");
    println!("cargo:rerun-if-env-changed=MCRS_BUILD_COMMIT");
    println!("cargo:rerun-if-changed=build.rs");
    if let Ok(head) = std::fs::read_to_string(git.join("HEAD")) {
        println!("cargo:rerun-if-changed={}", git.join("HEAD").display());
        if let Some(r) = head.trim().strip_prefix("ref: ") {
            println!("cargo:rerun-if-changed={}", git.join(r).display());
        }
        println!("cargo:rerun-if-changed={}", git.join("packed-refs").display());
    }
    let commit = std::env::var("MCRS_BUILD_COMMIT").ok().filter(|s| !s.is_empty()).or_else(|| {
        let o = Command::new("git").args(["rev-parse", "--short=12", "HEAD"]).current_dir(&manifest).output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_owned()).filter(|s| !s.is_empty())
    });
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let rv = Command::new(rustc)
        .arg("--version")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_else(|| "rustc unknown".into());
    println!("cargo:rustc-env=MCRS_GIT_COMMIT={}", commit.unwrap_or_else(|| "unknown".into()));
    println!("cargo:rustc-env=MCRS_RUSTC_VERSION={rv}");
}
