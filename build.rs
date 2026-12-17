fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows" {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("micmute.ico");
        res.set_manifest_file("assets/MicMute.manifest");
        res.set("ProductName", "MicMute");
        res.set("FileDescription", "MicMute — Native Windows Microphone Control");
        res.set("LegalCopyright", "MIT License");
        res.compile().expect("Failed to compile Windows resources");
    }
    println!("cargo:rerun-if-changed=micmute.ico");
    println!("cargo:rerun-if-changed=assets/MicMute.manifest");
}
