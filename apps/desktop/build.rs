fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/icon.ico");
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .set("ProductName", "Zestrel")
            .set("FileDescription", "Zestrel")
            .set("CompanyName", "Drew Chase")
            .set("LegalCopyright", "Copyright (c) 2026 Drew Chase")
            .compile()
            .expect("the icon can be added to the program");
    }
}
