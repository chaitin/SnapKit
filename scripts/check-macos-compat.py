#!/usr/bin/env python3
"""检查最终通用模块。仅查 minos 或在整个文件里搜索选择子会漏掉回退被裁剪的问题。"""

import re
import subprocess
import sys


def output(*args):
    return subprocess.check_output(args, text=True)


def functions(arch, binary, names):
    # otool -p 也会继续输出后面的函数。按符号精确分段，避免借用别处的版本判断。
    bodies = {name: [] for name in names}
    current = None
    with subprocess.Popen(['otool', '-arch', arch, '-tvV', binary],
                          stdout=subprocess.PIPE, text=True) as proc:
        for line in proc.stdout:
            if line.endswith(':\n') and not line[0].isdigit():
                current = bodies.get(line[:-2])
            elif current is not None:
                current.append(line)
        if proc.wait():
            raise SystemExit(f'{arch}: otool 反汇编失败')
    return {name: ''.join(lines) for name, lines in bodies.items()}


def argument(arch, code, reg, value):
    # __isPlatformVersionAtLeast(platform, major, minor, patch) 的第二、三个参数。
    number = rf'(?:{value}|{hex(value)})\b'
    if arch == 'arm64':
        return re.search(rf'\bw{reg},\s*#{number}', code)
    register = 'esi' if reg == 1 else 'edx'
    return re.search(rf'\${number},\s*%{register}\b', code)


def cursor_guards(arch, body):
    # Xcode 的 Intel 反汇编可能把复用 SEL 寄存器的第二次消息也标为 respondsToSelector:。
    # 按实际调用指令定位：版本查询 -> 选择子查询 -> 新光标。不能把加载 SEL 当作调用。
    insns = [(int(addr, 16), op, args) for addr, op, args in re.findall(
        r'^([0-9a-f]+)\s+(\S+)[ \t]*(.*)$', body, re.MULTILINE)]
    calls = [i for i, (_, op, _) in enumerate(insns) if op in ('bl', 'blr', 'call', 'callq')]
    pos = next((j for j, i in enumerate(calls) if '___isPlatformVersionAtLeast' in insns[i][2]), None)
    if pos is None or len(calls) < pos + 3:
        return False
    version, selector, send = calls[pos:pos+3]
    if 'respondsToSelector' not in insns[selector][2]:
        return False
    api = 'frameResizeCursorFromPosition:inDirections:'
    if not any(api in args for _, _, args in insns[version+1:send+1]):
        return False
    if arch == 'arm64' and api not in insns[send][2]:
        return False

    # 只接受消耗返回值的零分支，两个失败出口必须汇合到新 API 之后的旧光标分派。
    def zero_branch(start, end):
        for i in range(start + 1, end):
            _, op, args = insns[i]
            if arch == 'arm64':
                if not ((op == 'cbz' and re.match(r'[wx]0,', args)) or
                        (op == 'tbz' and re.match(r'[wx]0,\s*#(?:0x)?0,', args))):
                    continue
            else:
                _, test, operands = insns[i-1]
                if op not in ('je', 'jz') or not test.startswith('test') or not re.match(
                        r'(%eax|%al),\s*\1\b', operands):
                    continue
            target = re.match(r'\s*0x([0-9a-f]+)\b', args.rsplit(',', 1)[-1])
            if target:
                return int(target[1], 16)
        return None

    fallback = zero_branch(version, selector)
    if fallback is None or fallback != zero_branch(selector, send):
        return False
    entry = next((i for i, (addr, _, _) in enumerate(insns) if addr == fallback), None)
    if entry is None or entry <= send:
        return False
    legacy = '\n'.join(args for _, _, args in insns[entry:])
    return all(name in legacy for name in ('resizeLeftRightCursor', 'resizeUpDownCursor', '_diagonalCursor'))


def check(arch, minimum, binary):
    errors = []
    # Desktop 的最低宿主是 13.0；不能为了适配它而提升 SDK 原有切片下限。
    loads = output('otool', '-arch', arch, '-l', binary).split('Load command ')
    targets = []
    for cmd in loads:
        if 'LC_BUILD_VERSION' in cmd:
            # 这里的 version 是链接器版本，只有 minos 是部署版本。
            targets.extend(re.findall(r'\bminos\s+([0-9.]+)', cmd))
        elif 'LC_VERSION_MIN_MACOSX' in cmd:
            targets.extend(re.findall(r'\bversion\s+([0-9.]+)', cmd))
    if len(targets) != 1 or targets[0] not in (minimum, minimum + '.0'):
        errors.append(f'部署目标不是 {minimum}')
    if any(tuple(map(int, v.split('.'))) > (13, 0, 0) for v in targets):
        errors.append('部署目标超过 macOS 13.0')
    framework = [cmd for cmd in loads if '/ScreenCaptureKit.framework/' in cmd]
    if len(framework) != 1 or 'LC_LOAD_WEAK_DYLIB' not in framework[0]:
        errors.append('ScreenCaptureKit 未弱链接')
    imports = output('nm', '-arch', arch, '-mu', binary).splitlines()
    if not any('_SCScreenshotManager ' in line and 'weak' in line for line in imports):
        errors.append('缺少 SCScreenshotManager 弱引用')

    versions = {
        '_sk_cursor': 15,
        '-[SnapKitRegionStream startFailed:error:]': 14,
        '-[SnapKitRegionStream pollAt:wheel:flush:]': 14,
        '_sk_scroll_available': 12,
        '_sk_rec_supported': 12,
    }
    for name, body in functions(arch, binary, versions).items():
        major = versions[name]
        before, guard, after = body.partition('___isPlatformVersionAtLeast')
        if not guard or not argument(arch, before, 1, major) or (
                major == 12 and not argument(arch, before, 2, 3)):
            errors.append(f'{name} 缺少 macOS {major}.{3 if major == 12 else 0} 判断')
        if name == '_sk_cursor' and not cursor_guards(arch, body):
            errors.append(f'{name} 缺少受保护的新光标路径或旧版回退')
        if 'pollAt:' in name and 'captureSampleBufferWithFilter:' not in after:
            errors.append(f'{name} 缺少受保护的单帧路径')
    for error in errors:
        print(f'{arch}: {error}', file=sys.stderr)
    if not errors:
        print(f'{arch}: 部署目标 {minimum}，光标、单帧、长截图、录屏守卫和弱链接通过')
    return not errors


if __name__ == '__main__':
    if len(sys.argv) != 2:
        raise SystemExit('用法：python3 scripts/check-macos-compat.py 通用模块.node')
    results = [check(arch, minimum, sys.argv[1])
               for arch, minimum in [('arm64', '11.0'), ('x86_64', '10.12')]]
    sys.exit(0 if all(results) else 1)
