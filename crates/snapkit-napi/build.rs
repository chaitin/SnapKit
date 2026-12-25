fn main() {
    println!("cargo:rerun-if-env-changed=SNAPKIT_BUILD_ID");
    if std::env::var("TARGET").as_deref() == Ok("x86_64-pc-windows-msvc") {
        // PE 子系统只编码主次版本，不能替代对 17763 等具体构建的运行测试。
        println!("cargo:rustc-cdylib-link-arg=/SUBSYSTEM:WINDOWS,10.00");
    }
    // 依赖 crate 的 rustc-link-arg 不传递给最终的 cdylib。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
    }
    // Windows 由 napi-sys 在加载时从 Node/Electron 宿主解析符号，不链接额外的 libnode.dll。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        napi_build::setup();
    }
}
