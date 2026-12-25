#!/usr/bin/env python3
"""在构建机及 npm pack 后检查 ELF，不执行待检查的模块。"""
import os
import re
import subprocess
import sys
import tarfile
import tempfile


MACHINES = {'x64': ('Advanced Micro Devices X86-64', 'ld-linux-x86-64.so.2'),
            'arm64': ('AArch64', 'ld-linux-aarch64.so.1')}
# EL8: glibc 2.28、GCC 8 / libstdc++。不能只看 GLIBC，也不能按字符串排序。
LIMITS = {'GLIBC': (2, 28), 'GLIBCXX': (3, 4, 25), 'CXXABI': (1, 3, 11), 'GCC': (8, 0, 0)}
LIBS = set('''libc.so.6 libm.so.6 libdl.so.2 libpthread.so.0 librt.so.1 libgcc_s.so.1
              libstdc++.so.6 libEGL.so.1 libgbm.so.1 libpipewire-0.3.so.0 libxcb.so.1'''.split())


def inspect(arch, path):
    machine, loader = MACHINES[arch]
    text = subprocess.check_output(['readelf', '-W', '-h', '-d', '-V', '--dyn-syms', path],
                                   env=dict(os.environ, LC_ALL='C'), universal_newlines=True)
    if not (re.search(r'Class:\s+ELF64', text) and re.search(r'Data:.*little endian', text)
            and re.search(r'Type:\s+DYN\b', text) and re.search(r'Machine:\s+' + machine + r'\s', text)
            and re.search(r'FUNC\s+GLOBAL\s+DEFAULT\s+\d+\s+napi_register_module_v1\b', text)):
        raise ValueError('架构、ELF 类型或 Node-API 入口不符')
    needed = set(re.findall(r'\(NEEDED\).*?\[([^\]]+)\]', text))
    unexpected = needed - LIBS - {loader}
    if 'libc.so.6' not in needed or unexpected or re.search(r'\((?:RPATH|RUNPATH)\)', text):
        raise ValueError('动态依赖或库搜索路径不符：' + ', '.join(sorted(needed)))
    # .gnu.version_r 包括弱引用。拒绝 GLIBC_PRIVATE、GLIBC_ABI_* 和未知命名空间。
    maximum = {}
    for name in re.findall(r'\bName:\s+(\S+)\s+Flags:', text):
        prefix, _, number = name.partition('_')
        if prefix not in LIMITS or not re.fullmatch(r'\d+(?:\.\d+)+', number):
            raise ValueError('未审查的符号版本：' + name)
        version = tuple(map(int, number.split('.')))
        maximum[prefix] = max(version, maximum.get(prefix, ()))
    if 'GLIBC' not in maximum:
        raise ValueError('缺少 GLIBC 版本需求表')
    for prefix, version in maximum.items():
        if version > LIMITS[prefix]:
            symbols = sorted(set(re.findall(r'\bUND\s+(\S+@' + prefix + '_' +
                                           re.escape('.'.join(map(str, version))) + r')\b', text)))
            raise ValueError(f'{prefix} {version} 超过 {LIMITS[prefix]}：' + ', '.join(symbols))
    print(f'{arch}: {maximum}，依赖：' + ', '.join(sorted(needed)))


def package(path):
    errors = []
    with tarfile.open(path, 'r:gz') as archive:
        for arch in MACHINES:
            name = f'package/native/snapkit-linux-{arch}.node'
            members = [m for m in archive.getmembers() if m.name == name]
            if len(members) != 1 or not members[0].isfile():
                raise ValueError(f'{name} 缺失、重复或不是普通文件')
            with tempfile.NamedTemporaryFile() as f:
                f.write(archive.extractfile(members[0]).read())
                f.flush()
                try:
                    inspect(arch, f.name)
                except ValueError as error:
                    errors.append(f'{name}: {error}')
    if errors:
        raise ValueError('\n'.join(errors))


if __name__ == '__main__':
    try:
        if len(sys.argv) == 2:
            package(sys.argv[1])
        elif len(sys.argv) == 3 and sys.argv[1] in MACHINES:
            inspect(sys.argv[1], sys.argv[2])
        else:
            raise SystemExit('用法：check-linux-abi.py 发布包.tgz 或 check-linux-abi.py x64|arm64 模块.node')
    except ValueError as error:
        raise SystemExit(f'Linux ABI 检查失败：{error}')
