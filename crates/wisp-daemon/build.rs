//! Embeds the app icon (ID 1, shown by Explorer / Task Manager / Alt-Tab), the tray icons
//! (ID 2 running, ID 3 paused) and the version-info name into `wisp.exe`.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icons = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icon");
    let icon = |name: &str| {
        let path = icons.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        path.to_string_lossy().into_owned()
    };
    winresource::WindowsResource::new()
        .set_icon(&icon("wisp.ico"))
        .set_icon_with_id(&icon("wisp-tray.ico"), "2")
        .set_icon_with_id(&icon("wisp-tray-paused.ico"), "3")
        .set("FileDescription", "wisp")
        .set("ProductName", "wisp")
        .compile()
        .expect("failed to embed wisp.exe resources (needs rc.exe from the Windows SDK)");
}
