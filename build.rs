fn main() {
    // Debug builds carry element debug info so the headless UI tests
    // (tests/ui_headless.rs) can find elements; release builds don't.
    let debug_build = std::env::var("PROFILE").is_ok_and(|profile| profile == "debug");
    // The interface in Arabic too: each string's translation, whatever
    // component it is in, chosen in Settings → General.
    println!("cargo:rerun-if-changed=i18n");
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_debug_info(debug_build)
        .with_bundled_translations("i18n")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app-window.slint", config)
        .expect("failed to compile the Slint UI");

    // The Windows program carries its icon and name for Explorer, the taskbar
    // and Task Manager. Cross builds use MinGW's windres by themselves.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        const MANIFEST: &str = "packaging/windows/cliptera.exe.manifest";
        println!("cargo:rerun-if-changed=assets/icon.ico");
        println!("cargo:rerun-if-changed={MANIFEST}");
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("assets/icon.ico")
            .set_manifest_file(MANIFEST)
            .set("ProductName", "Cliptera")
            .set("FileDescription", "Cliptera");
        resource
            .compile()
            .expect("failed to add the icon and manifest to the Windows program");
    }
}
