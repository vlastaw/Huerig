//! Embed the Windows executable icon. Cargo does not do this on its own.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-env-changed=RC");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon = manifest.join("assets").join("icon.ico");
    assert!(icon.is_file(), "missing {}", icon.display());

    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let rc_path = out.join("huerig.rc");
    let res_path = out.join("huerig.res");
    let icon_rc = icon.display().to_string().replace('\\', "\\\\");
    fs::write(&rc_path, format!("1 ICON \"{icon_rc}\"\n")).expect("write huerig.rc");

    let rc = find_rc().expect("rc.exe not found; install the Windows SDK");
    let status = Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_path)
        .arg(&rc_path)
        .status()
        .unwrap_or_else(|error| panic!("cannot run {}: {error}", rc.display()));
    assert!(status.success(), "{} failed", rc.display());

    println!("cargo:rustc-link-arg-bins={}", res_path.display());
}

fn find_rc() -> Option<PathBuf> {
    if let Ok(explicit) = env::var("RC") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }

    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = fs::read_dir(kits)
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_dir())
        .collect();
    versions.sort();
    versions.reverse();

    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86") => "x86",
        Ok("aarch64") => "arm64",
        _ => "x64",
    };

    versions
        .into_iter()
        .map(|version| version.join(arch).join("rc.exe"))
        .find(|path| path.is_file())
}
