//! Build script for `vmsensors-win`.
//!
//! On Windows targets, runs `ctrpp.exe` against `manifest/vmsensors.man` and compiles
//! the generated `.rc` file with `rc.exe` so the Perflib v2 string/counter resources
//! are embedded directly into `vmsensors-win.exe`.

fn main() {
    println!("cargo:rerun-if-changed=../../manifest/vmsensors.man");
    println!("cargo:rerun-if-env-changed=VMSENSORS_SKIP_CTRPP");

    #[cfg(target_os = "windows")]
    compile_perflib_resources();
}

#[cfg(target_os = "windows")]
fn compile_perflib_resources() {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    if std::env::var("VMSENSORS_SKIP_CTRPP").as_deref() == Ok("1") {
        println!("cargo:warning=VMSENSORS_SKIP_CTRPP=1 set; skipping ctrpp.exe/rc.exe embedding");
        return;
    }

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR not set"));
    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));
    let manifest_path = manifest_dir.join("../../manifest/vmsensors.man");

    let (ctrpp, rc) = match find_sdk_tools() {
        Some(tools) => tools,
        None => {
            println!(
                "cargo:warning=Windows SDK ctrpp.exe/rc.exe not found; Perflib resources will not be embedded. Install Windows 10/11 SDK or set VMSENSORS_SKIP_CTRPP=1."
            );
            return;
        }
    };

    let rc_out = out_dir.join("vmsensors_counters.rc");
    let header_out = out_dir.join("vmsensors_counters.h");
    let res_out = out_dir.join("vmsensors_counters.res");

    let status = Command::new(&ctrpp)
        .arg("-o")
        .arg(&header_out)
        .arg("-rc")
        .arg(&rc_out)
        .arg(&manifest_path)
        .status()
        .expect("failed to execute ctrpp.exe");
    assert!(status.success(), "ctrpp.exe failed with status {status}");

    let status = Command::new(&rc)
        .arg("/fo")
        .arg(&res_out)
        .arg(&rc_out)
        .status()
        .expect("failed to execute rc.exe");
    assert!(status.success(), "rc.exe failed with status {status}");

    println!("cargo:rustc-link-arg-bins={}", res_out.display());
}

#[cfg(target_os = "windows")]
fn find_sdk_tools() -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    use std::path::PathBuf;

    // 1. Check PATH first (e.g. Developer Command Prompt / GitHub Actions).
    if let (Some(c), Some(r)) = (which("ctrpp.exe"), which("rc.exe")) {
        return Some((c, r));
    }

    // 2. Scan standard Windows Kits installation directory.
    let kits_bin = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&kits_bin)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    versions.reverse();

    for ver in versions {
        let arch_dir = ver.join("x64");
        let ctrpp = arch_dir.join("ctrpp.exe");
        let rc = arch_dir.join("rc.exe");
        if ctrpp.is_file() && rc.is_file() {
            return Some((ctrpp, rc));
        }
    }

    None
}

#[cfg(target_os = "windows")]
fn which(binary: &str) -> Option<std::path::PathBuf> {
    let path_env = std::env::var_os("PATH")?;
    std::env::split_paths(&path_env)
        .map(|dir| dir.join(binary))
        .find(|p| p.is_file())
}
