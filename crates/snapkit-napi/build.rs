fn main() {
    println!("cargo:rerun-if-env-changed=SNAPKIT_BUILD_ID");
    // Windows 由 napi-sys 在加载时从 Node/Electron 宿主解析符号，不链接额外的 libnode.dll。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        napi_build::setup();
    }
}
