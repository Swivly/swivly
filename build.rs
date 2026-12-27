fn main() {
    println!("cargo:rerun-if-changed=assets/branding/swivly.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/branding/swivly.ico");
        res.set("ProductName", "Swivly");
        res.set("FileDescription", "Swivly browser");
        res.set("CompanyName", "Swivly");
        res.set("LegalCopyright", "MIT license");
        res.set("OriginalFilename", "swivly.exe");
        if let Err(err) = res.compile() {
            println!("cargo:warning=could not set the Windows icon: {err}");
        }
    }
}
