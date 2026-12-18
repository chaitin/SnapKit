"""用 LaunchServices 启动指定的开发宿主，仅输出 SnapKit 固定格式的耗时。"""
import os
from pathlib import Path
import re
import select
import subprocess
import sys
import tempfile


def main():
    if sys.platform != "darwin" or len(sys.argv) < 2:
        raise SystemExit("用法：python3 scripts/trace-macos.py /path/to/Host.app [宿主参数...]")
    app = Path(sys.argv[1]).resolve(strict=True)
    if not app.is_dir() or app.suffix != ".app":
        raise SystemExit("请传入开发用 .app 路径")
    allowed = re.compile(
        rb"\[SnapKit:trace\] request=\d+ screen=-?\d+ stage=[a-z_]+ delta_us=\d+ total_us=\d+"
        rb"|\[SnapKit:host\] stage=(?:shortcut|unlocked|provider|ready|capture|submitted) total_us=\d+"
    )
    # 不把宿主的 stderr 落盘；临时目录退出即清理。读写方式打开，避免宿主未启动时阻塞。
    with tempfile.TemporaryDirectory(prefix="snapkit-trace-") as temp:
        pipe = Path(temp) / "timings"
        os.mkfifo(pipe, 0o600)
        fd = os.open(pipe, os.O_RDWR | os.O_NONBLOCK)
        try:
            args = ["/usr/bin/open", "-n", "-W", "--env", "SNAPKIT_TRACE=1", "--stderr", str(pipe), str(app)]
            if sys.argv[2:]:
                args.extend(["--args", *sys.argv[2:]])
            with subprocess.Popen(args, stdout=subprocess.DEVNULL) as child:
                pending = b""
                while True:
                    if select.select([fd], [], [], 0.25)[0]:
                        lines = (pending + os.read(fd, 65536)).split(b"\n")
                        pending = lines.pop()[-256:]
                        for line in lines:
                            if allowed.fullmatch(line):
                                print(line.decode("ascii"), flush=True)
                    elif child.poll() is not None:
                        return child.returncode
        finally:
            os.close(fd)


if __name__ == "__main__":
    sys.exit(main())
