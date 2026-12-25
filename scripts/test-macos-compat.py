#!/usr/bin/env python3
"""在成品的内存反汇编上做负例，不修改或重新签名 .node。"""
import re
import runpy
import sys
from pathlib import Path

check = runpy.run_path(str(Path(__file__).with_name('check-macos-compat.py')))
for arch in ('arm64', 'x86_64'):
    code = check['functions'](arch, sys.argv[1], ['_sk_cursor'])['_sk_cursor']
    guards = check['cursor_guards']
    if not guards(arch, code):
        raise SystemExit(f'{arch}: 原始光标保护不完整')
    # 仅移除版本和选择子返回值的零判断，保留种类判断和回退 switch 的干扰分支。
    start = code.index('___isPlatformVersionAtLeast')
    pattern = r'\b(?:cbz|tbz)\s+[wx]0,' if arch == 'arm64' else r'\bj(?:e|z)\s+0x'
    branches = list(re.finditer(pattern + r'[^\n]*', code[start:]))[:2]
    if len(branches) != 2:
        raise SystemExit(f'{arch}: 无法定位两个守卫')
    for branch in branches:
        for replacement in ('nop', re.sub(r'0x[0-9a-f]+$', '0x0', branch[0])):
            changed = code[:start + branch.start()] + replacement + code[start + branch.end():]
            if guards(arch, changed):
                raise SystemExit(f'{arch}: 未发现失效的分支 {branch[0]}')
    print(f'{arch}: 删除守卫、改错跳转目标均已拦截')
