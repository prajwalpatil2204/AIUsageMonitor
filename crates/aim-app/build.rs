fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("the interface does not compile");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("icons/icon.ico")
            .set("ProductName", "AI Usage Monitor")
            .set("FileDescription", "AI Usage Monitor")
            .set("CompanyName", "Prajwal Patil")
            .set("LegalCopyright", "(c) 2026 Prajwal Patil. MIT License");
        resource.compile().expect("the program icon could not be embedded");
    }
}
