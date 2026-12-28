fn main() {
    println!("cargo:rerun-if-changed=res/gui.manifest");
    println!("cargo:rerun-if-changed=res/AppIcon.ico");

    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }

    let mut res = winresource::WindowsResource::new();
    res.set_icon_with_id("res/AppIcon.ico", "1");
    res.set_manifest_file("res/gui.manifest");
    res.set("ProductName", "YAHBackup");
    res.set("FileDescription", "Yet Another Hardlink-based Backup GUI");
    res.set("LegalCopyright", "Copyright (c) 2026 Dominik Klein");
    res.compile().expect("failed compiling YAHBackup Windows resources");
}
