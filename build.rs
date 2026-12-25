fn main() {
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=macos/deployment-targets");
        println!("cargo:rerun-if-changed=macos/panel.m");
        println!("cargo:rerun-if-changed=macos/scroll.inc");
        println!("cargo:rerun-if-changed=macos/record.m");
        println!("cargo:rerun-if-changed=macos/recording");
        // 外部 Rust 项目不会运行我们的打包脚本。不能让 cc 按当前 SDK 裁掉 @available。
        let target = std::env::var("TARGET").unwrap();
        let minimum = include_str!("macos/deployment-targets")
            .lines()
            .filter_map(|line| line.split_once(' '))
            .find(|(triple, _)| *triple == target)
            .expect("未配置 macOS 部署目标")
            .1;
        cc::Build::new()
            .env("MACOSX_DEPLOYMENT_TARGET", minimum)
            .file("macos/panel.m")
            .file("macos/record.m")
            .file("macos/recording/controls.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .flag("-Werror=unguarded-availability")
            .flag("-Werror=unguarded-availability-new")
            .compile("snapkit_panel");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=QuartzCore");
        println!("cargo:rustc-link-lib=framework=CoreMedia");
        println!("cargo:rustc-link-lib=framework=CoreVideo");
        // XCap 也会引入这个框架；最终链接时仍需显式声明为可选。
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
    }
}
