//! On Windows, puts Code Arena's icon into `code-arena.exe` and `code-arena-ide.exe`, and gives their main thread the
//! stack Linux and macOS give it. MSVC's linker takes the resource file as it is; MinGW's takes it once `windres` has
//! made it an object file.
use std::path::PathBuf;
use std::process::Command;

#[path = "src/winres.rs"]
mod winres;

/// The main thread's stack on Windows, in bytes (tests/cli.rs reads it in the programs built).
const MAIN_STACK: u64 = 8 * 1024 * 1024;

fn main() {
    const ICON: &str = "../../assets/icon/code-arena.ico";
    for path in ["build.rs", "src/winres.rs", ICON] {
        println!("cargo:rerun-if-changed={path}");
    }
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") != "windows" {
        return;
    }
    // The main thread's stack, as Linux and macOS give theirs (8 MiB), where Windows gives 1 MiB: the session (a
    // turn, a sub-agent's in it, the IDE's driver) runs on the main thread, and a debug build's needs more than 1 MiB.
    let stack = if var("CARGO_CFG_TARGET_ENV") == "msvc" {
        format!("/STACK:{MAIN_STACK}")
    } else {
        format!("-Wl,--stack,{MAIN_STACK}")
    };
    println!("cargo:rustc-link-arg-bins={stack}");
    let ico = std::fs::read(PathBuf::from(var("CARGO_MANIFEST_DIR")).join(ICON)).expect("the icon");
    let out = PathBuf::from(var("OUT_DIR"));
    let res = out.join("icon.res");
    std::fs::write(&res, winres::from_ico(&ico).expect("an .ico file")).expect("icon.res");
    let linked = if var("CARGO_CFG_TARGET_ENV") == "msvc" {
        res
    } else {
        let object = out.join("icon.o");
        let windres = format!("{}-w64-mingw32-windres", var("CARGO_CFG_TARGET_ARCH"));
        let made = Command::new(&windres).args(["-J", "res", "-O", "coff"]).arg(&res).arg(&object).status();
        if !made.is_ok_and(|s| s.success()) {
            println!("cargo:warning={windres} could not be run: the programs are built without their icon");
            return;
        }
        object
    };
    println!("cargo:rustc-link-arg-bins={}", linked.display());
}
