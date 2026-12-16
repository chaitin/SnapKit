use snapkit::{Error, Result, Target};
use std::process::ExitCode;

const USAGE: &str = "用法：snapkit capture (--clipboard | --stdout | --output 文件.png) [--timings]
      snapkit warmup [--timings]
      snapkit version --json
拖动框选，按 Enter 确认；Esc 或右键取消。";

fn parse<'a>(args: &[&'a str]) -> Result<(Option<Target>, bool, Option<&'a str>)> {
    match args {
        ["warmup"] => return Ok((None, false, None)),
        ["warmup", "--timings"] => return Ok((None, true, None)),
        _ => {}
    }
    let ["capture", options @ ..] = args else {
        return Err(Error::Argument);
    };
    let mut target = None;
    let mut timings = false;
    let mut path = None;
    let mut iter = options.iter().copied();
    while let Some(arg) = iter.next() {
        match arg {
            "--output" if target.is_none() => {
                let file = iter
                    .next()
                    .filter(|s| !s.is_empty() && !s.starts_with('-'))
                    .ok_or(Error::Argument)?;
                path = Some(file);
                target = Some(Target::File);
            }
            "--stdout" if target.is_none() => target = Some(Target::Stdout),
            "--clipboard" if target.is_none() => target = Some(Target::Clipboard),
            "--timings" if !timings => timings = true,
            _ => return Err(Error::Argument),
        }
    }
    target.ok_or(Error::Argument)?;
    Ok((target, timings, path))
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let args: Vec<_> = args
        .iter()
        .map(|arg| arg.to_str().ok_or(Error::Argument))
        .collect::<Result<_>>()?;
    match args.as_slice() {
        ["--help" | "-h"] => {
            eprintln!("{USAGE}");
            Ok(())
        }
        ["version", "--json"] => {
            println!(
                r#"{{"version":"{}","protocol":1}}"#,
                env!("CARGO_PKG_VERSION")
            );
            Ok(())
        }
        _ => {
            let (target, timings, path) = parse(&args)?;
            snapkit::invoke(target, timings, path.map(std::path::Path::new))
        }
    }
}

fn main() -> ExitCode {
    let Err(err) = run() else {
        return ExitCode::SUCCESS;
    };
    let hint = match err {
        Error::Cancelled => "",
        Error::Argument => USAGE,
        Error::Busy => "已有截图正在进行，请勿自动重试",
        Error::Permission if cfg!(target_os = "macos") => {
            "请在系统设置 → 隐私与安全性 → 录屏中允许 SnapKit，按系统提示退出后重新调用"
        }
        Error::Permission => "请检查系统屏幕录制权限",
        Error::Unavailable => "请检查图形会话、GPU 或系统截图服务",
        Error::Capture => "取帧失败、显示器布局变化或超出资源限制",
        Error::Output => "请检查剪贴板、输出管道或目标文件（不覆盖已有文件）",
        Error::Connection => "请检查 SnapKit 截图服务是否已安装、可启动；连接中断后不要自动重试",
        Error::Incompatible => "请使用同一份 SnapKit 安装包内的客户端和服务",
    };
    eprintln!("{} {hint}", err.name());
    ExitCode::from(err as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exactly_one_explicit_destination() {
        assert_eq!(
            parse(&["capture", "--stdout"]),
            Ok((Some(Target::Stdout), false, None))
        );
        assert_eq!(
            parse(&["capture", "--timings", "--clipboard"]),
            Ok((Some(Target::Clipboard), true, None))
        );
        assert_eq!(parse(&["warmup"]), Ok((None, false, None)));
        assert_eq!(
            parse(&["capture", "--output", "测试 1.png"]),
            Ok((Some(Target::File), false, Some("测试 1.png")))
        );
        for args in [
            &["capture"][..],
            &["capture", "--stdout", "--clipboard"],
            &["capture", "--stdout", "--stdout"],
            &["capture", "--silent"],
            &["capture", "--output"],
            &["capture", "--output", "--stdout"],
            &["capture", "--output", "a.png", "--clipboard"],
            &["warmup", "--clipboard"],
        ] {
            assert_eq!(parse(args), Err(Error::Argument));
        }
    }
}
