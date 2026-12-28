fn main() {
    println!("cargo:rerun-if-changed=res/cli.manifest");

    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }

    let mut res = winresource::WindowsResource::new();
    res.set_manifest_file("res/cli.manifest");
    res.set("ProductName", "Yet Another Hardlink-based Backup-tool");
    res.set("FileDescription", "Yet Another Hardlink-based Backup-tool");
    res.set("LegalCopyright", "Copyright (c) 2019 - 2026 Dominik Klein");
    res.compile().expect("failed compiling yahb CLI Windows resources");
}
