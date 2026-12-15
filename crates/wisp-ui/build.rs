//! Embeds the app icon (ID 1: Explorer, Task Manager, title bar, Alt-Tab) and the version-info
//! name into `wisp-ui.exe`.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icon = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icon/wisp.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    winresource::WindowsResource::new()
        .set_icon(&icon.to_string_lossy())
        .set("FileDescription", "wisp Settings")
        .set("ProductName", "wisp")
        .compile()
        .expect("failed to embed wisp-ui.exe resources (needs rc.exe from the Windows SDK)");
}
