use std::{env, fs, path::Path};

// Windows: the exe's icon (resource 1) for Explorer, the taskbar and the tray.
// The assets go next to the exe, where drawnui reads them first.
fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=icon.ico");
    println!("cargo:rerun-if-changed=assets");
    let target = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target == "windows" {
        embed_resource::compile("app.rc", embed_resource::NONE).manifest_optional().unwrap();
    }
    // OUT_DIR is target/<profile>/build/<package>-<hash>/out; the exe is in target/<profile>.
    let out = env::var("OUT_DIR").unwrap();
    let exe_folder = Path::new(&out).ancestors().nth(3).unwrap();
    let assets = exe_folder.join("assets");
    fs::create_dir_all(&assets).unwrap();
    for entry in fs::read_dir("assets").unwrap().flatten() {
        fs::copy(entry.path(), assets.join(entry.file_name())).unwrap();
    }
    if target == "macos" || target == "linux" {
        fs::copy("icon.ico", exe_folder.join("icon.ico")).unwrap();
    }
}
