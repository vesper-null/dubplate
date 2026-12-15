// Windows builds: the app icon (assets/icons/dubplate.ico) goes into dubplate.exe, for Explorer and the
// taskbar. It's made with windres, the resource compiler of the mingw-w64 toolchain the Windows build
// uses (tools/build-windows.sh). Other systems: nothing to do (the Mac app gets its icon from
// tools/build-macos.sh).
use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icons/dubplate.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("gnu") {
        println!("cargo:warning=no app icon: only the mingw-w64 (gnu) Windows build adds it");
        return;
    }
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let ico = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets/icons/dubplate.ico");
    let rc = out.join("icon.rc");
    let obj = out.join("icon.o");
    // the path in quotes, with forward slashes (windres reads backslashes as escapes)
    std::fs::write(&rc, format!("1 ICON \"{}\"\n", ico.display().to_string().replace('\\', "/")))
        .expect("writing icon.rc");
    let windres = env::var("WINDRES").unwrap_or_else(|_| "x86_64-w64-mingw32-windres".into());
    let ok = Command::new(&windres)
        .arg(&rc)
        .args(["-O", "coff", "-o"])
        .arg(&obj)
        .status()
        .unwrap_or_else(|e| panic!("{windres} didn't start: {e}"));
    assert!(ok.success(), "{windres} failed on {}", rc.display());
    println!("cargo:rustc-link-arg-bins={}", obj.display());
}
