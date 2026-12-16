fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        println!("cargo:rerun-if-changed=macos/panel.m");
        println!("cargo:rerun-if-changed=macos/scroll.inc");
        cc::Build::new()
            .file("macos/panel.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("snapkit_panel");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=QuartzCore");
        println!("cargo:rustc-link-lib=framework=CoreMedia");
        println!("cargo:rustc-link-lib=framework=CoreVideo");
        println!("cargo:rustc-link-lib=framework=ScreenCaptureKit");
    }
}
