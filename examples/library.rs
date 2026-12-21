use snapkit::{Capture, Output, SnapKit};
fn main() -> snapkit::Result<()> {
    let kit = SnapKit::new();
    kit.init()?;
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|s| s == "record") {
        let mut options =
            snapkit::RecordingOptions::new(args.next().ok_or(snapkit::Error::Argument)?);
        if let Some(ms) = args.next() {
            options.max_duration_ms = Some(
                ms.to_string_lossy()
                    .parse()
                    .map_err(|_| snapkit::Error::Argument)?,
            );
        }
        let recording = kit.start_recording(options)?;
        let control = recording.control();
        std::thread::spawn(move || {
            while !control.started() && !control.finished() {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            if control.started() {
                println!("正在录制");
                use std::io::IsTerminal;
                let input = std::io::stdin();
                if input.is_terminal() {
                    println!("可在终端按回车结束并保存录屏");
                    let mut line = String::new();
                    if input.read_line(&mut line).is_ok_and(|n| n > 0) {
                        control.stop();
                    }
                }
            }
        });
        match recording.wait() {
            Ok(r) => println!(
                "已保存无声 MP4：{} × {}，{} 毫秒，{} 字节",
                r.width, r.height, r.duration_ms, r.size_bytes
            ),
            Err(snapkit::Error::Cancelled) => println!("已取消"),
            Err(e) => return Err(e),
        }
        return Ok(());
    }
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
