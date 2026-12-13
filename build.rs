fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/icon.png");
    #[cfg(target_os = "windows")]
    {
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Screen Mark");
        res.set("CompanyName", "Real-Fruit-Snacks");
        res.set("FileDescription", env!("CARGO_PKG_DESCRIPTION"));
        res.set("LegalCopyright", "Copyright 2026 Real-Fruit-Snacks");
        res.compile().expect("winres resource compile failed");
    }
}
