//! Bakes the app icon (drawn by `src/icon.rs`) into the exe as resource 1, so
//! Explorer, desktop shortcuts and the taskbar show it.

#[path = "src/icon.rs"]
mod icon;

/// micfx.dll (the microphone effect) is its own crate, built here with its
/// own target dir (the outer build holds the main one) and embedded.
fn build_micfx(out: &std::path::Path) {
    let root = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("..").join("..");
    for d in ["crates/micfx/src", "crates/micfx-dsp/src", "crates/micfx-shared/src", "crates/micfx/Cargo.toml", "crates/micfx-dsp/Cargo.toml"] {
        println!("cargo:rerun-if-changed={}", root.join(d).display());
    }
    let target = root.join("target").join("micfx-embed");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut cmd = std::process::Command::new(cargo);
    cmd.current_dir(&root)
        .args(["build", "-p", "micfx", "--profile", "micfx", "--target-dir"])
        .arg(&target);
    // Don't hand the outer build's settings down (they'd retarget it).
    for (k, _) in std::env::vars() {
        if k.starts_with("CARGO_") && k != "CARGO_HOME" || k == "RUSTFLAGS" || k == "RUSTC_WRAPPER" {
            cmd.env_remove(k);
        }
    }
    // Everything inside the dll (no VC++ runtime needed in audiodg).
    cmd.env("RUSTFLAGS", "-C target-feature=+crt-static");
    let st = cmd.status().expect("cargo for micfx");
    assert!(st.success(), "building micfx.dll failed");
    // Zipped (Windows' own tar unpacks it at install): the model inside
    // doesn't shrink, the code does, by half.
    let zip = out.join("micfx.zip");
    let _ = std::fs::remove_file(&zip);
    let tar = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join(r"System32\tar.exe");
    let st = std::process::Command::new(tar)
        .arg("-a")
        .arg("-cf")
        .arg(&zip)
        .arg("-C")
        .arg(target.join("micfx"))
        .arg("micfx.dll")
        .status()
        .expect("tar");
    assert!(st.success(), "zipping micfx.dll failed");
}

fn main() {
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    build_micfx(&out);
    let ico = out.join("aobs.ico");
    std::fs::write(&ico, icon::app_ico()).unwrap();
    let rc = out.join("aobs.rc");
    let path = ico.to_string_lossy().replace('\\', "/");
    std::fs::write(&rc, format!("1 ICON \"{path}\"\n")).unwrap();
    embed_resource::compile(&rc, embed_resource::NONE).manifest_optional().unwrap();
}
