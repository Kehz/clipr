// Embeds the app icon into clipr.exe (shown in Explorer, the taskbar and shortcuts).
fn main() {
    println!("cargo:rerun-if-changed=assets/clipr.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/clipr.ico");
        if let Err(e) = res.compile() {
            // Not fatal: the exe just keeps the default icon.
            println!("cargo:warning=couldn't embed the app icon: {e}");
        }
    }
}
