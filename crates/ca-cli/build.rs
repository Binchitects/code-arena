//! On Windows, puts Code Arena's icon into `code-arena.exe` and `code-arena-ide.exe`. MSVC's linker takes the
//! resource file as it is; MinGW's takes it once `windres` has made it an object file.
use std::path::PathBuf;
use std::process::Command;

#[path = "src/winres.rs"]
mod winres;

fn main() {
    const ICON: &str = "../../assets/icon/code-arena.ico";
    for path in ["build.rs", "src/winres.rs", ICON] {
        println!("cargo:rerun-if-changed={path}");
    }
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") != "windows" {
        return;
    }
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
