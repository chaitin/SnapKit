use snapkit::{Capture, Output, SnapKit};
fn main() -> snapkit::Result<()> {
    let kit = SnapKit::new();
    kit.init()?;
    match kit.capture(Output::Png) {
        Ok(Capture::Png {
            width,
            height,
            bytes,
        }) => println!("选区 {width}×{height}，PNG 共 {} 字节", bytes.len()),
        Err(snapkit::Error::Cancelled) => println!("用户取消"),
        Ok(Capture::Handled) =>
        {
            #[cfg(target_os = "macos")]
            while kit.has_pins() {
                kit.pump_events();
            }
        }
        Err(e) => return Err(e),
        Ok(_) => return Err(snapkit::Error::Incompatible),
    }
    Ok(())
}
