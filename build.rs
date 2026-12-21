fn main() {
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=macos/panel.m");
        println!("cargo:rerun-if-changed=macos/scroll.inc");
        println!("cargo:rerun-if-changed=macos/record.m");
        println!("cargo:rerun-if-changed=macos/recording");
        cc::Build::new()
            .file("macos/panel.m")
            .file("macos/record.m")
            .file("macos/recording/controls.m")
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
