fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("icons/icon.ico")
            .set("ProductName", "TokenPulse")
            .set("FileDescription", "TokenPulse")
            .set("CompanyName", "Prajwal Patil")
            .set("LegalCopyright", "(c) 2026 Prajwal Patil. MIT License");
        resource.compile().expect("the program icon could not be embedded");
    }
}
