fn main() {
    println!("cargo:rerun-if-changed=icon.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("icon.ico");
        res.set("ProductName", "Voice Studio");
        res.set("FileDescription", "Voice Studio - real-time local speech to text");
        res.set("LegalCopyright", "MIT License");
        if let Err(e) = res.compile() {
            eprintln!("warning: failed to embed icon resources: {e}");
        }
    }
}
