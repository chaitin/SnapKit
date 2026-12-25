#!/usr/bin/env python3
"""从 npm tgz 读取 Windows PE，不加载二进制，也不查询构建机安装的 DLL。"""
import re
import sys
import tarfile
from collections import defaultdict
from hashlib import sha256
from pathlib import Path, PurePosixPath
from zipfile import ZipFile

import pefile


ADDON = 'package/native/snapkit-win32-x64.node'
# Microsoft.Windows.SDK.CPP.x64 10.0.17763.4，仅作为离线导入表数据，不执行或安装。
SDK_SHA256 = 'fefe826138d9c04a4ce02f6f94c781dbbab77dd07d47045792c5ef97acf666a1'
# 只允许已审查的 Windows 系统组件。新增非系统导入默认拒绝，不能由 Runner 的 PATH 兜底。
SYSTEM = set('''
    advapi32 bcrypt bcryptprimitives comctl32 comdlg32 crypt32 d3d11 d3d12 dcomp
    dwrite dwmapi dxgi gdi32 imm32 kernel32 kernelbase msvcp_win msvcrt ntdll
    ole32 oleaut32 opengl32 rpcrt4 sechost setupapi shell32 shlwapi user32
    ucrtbase userenv uxtheme version winmm ws2_32 wtsapi32
'''.split())


def system_dll(name):
    return name.endswith('.dll') and (name[:-4] in SYSTEM or re.fullmatch(
        r'(?:api|ext)-ms-win-[a-z0-9-]+-l\d+-\d+-\d+\.dll', name))


def baseline(path):
    if sha256(Path(path).read_bytes()).hexdigest() != SDK_SHA256:
        raise ValueError('Windows 17763 SDK 摘要不符')
    symbols = defaultdict(set)
    with ZipFile(path) as sdk:
        for name in sdk.namelist():
            if not name.lower().endswith('.lib'):
                continue
            data = sdk.read(name)
            if not data.startswith(b'!<arch>\n'):
                continue
            # COFF archive 中的 x64 short import：20 字节头，后接符号名、DLL 名。
            pos = 8
            while pos + 60 <= len(data):
                size = int(data[pos+48:pos+58])
                start = pos + 60
                pos = start + size + size % 2
                if data[start:start+8] != b'\0\0\xff\xff\0\0\x64\x86':
                    continue
                symbol, dll, _ = data[start+20:start+size].split(b'\0', 2)
                symbols[dll.decode('ascii').lower()].add(symbol.decode('ascii'))
    # Rust std 直接导入的 Windows 8.1+ 接口，不在此版本 SDK 的 .lib 中。
    symbols['bcryptprimitives.dll'].add('ProcessPrng')
    # UCRT 可以通过 API 集或系统宿主 DLL 导入。
    ucrt = set().union(*(s for dll, s in symbols.items() if dll.startswith('api-ms-win-crt-')))
    symbols['ucrtbase.dll'].update(ucrt)
    return symbols


def imports(data, addon):
    pe = pefile.PE(data=data, fast_load=True)
    if (pe.FILE_HEADER.Machine != 0x8664 or pe.OPTIONAL_HEADER.Magic != 0x20b
            or not pe.FILE_HEADER.IMAGE_FILE_DLL):
        raise ValueError('不是 Windows x64 PE32+ DLL')
    header = pe.OPTIONAL_HEADER
    for field in ('OperatingSystem', 'Subsystem'):
        version = (getattr(header, f'Major{field}Version'), getattr(header, f'Minor{field}Version'))
        if version > (10, 0):
            raise ValueError(f'PE {field} {version} 超过 Windows 10.0')
    pe.parse_data_directories(directories=[0, 1, 13])  # 导出、常规导入、延迟导入
    exports = getattr(pe, 'DIRECTORY_ENTRY_EXPORT', None)
    if addon and (not exports or not any(sym.name == b'napi_register_module_v1'
                                         for sym in exports.symbols)):
        raise ValueError('缺少 Node-API 入口')
    result = defaultdict(set)
    for index, attr in [(1, 'DIRECTORY_ENTRY_IMPORT'), (13, 'DIRECTORY_ENTRY_DELAY_IMPORT')]:
        entries = getattr(pe, attr, [])
        if pe.OPTIONAL_HEADER.DATA_DIRECTORY[index].VirtualAddress and not entries:
            raise ValueError(f'无法解析 {attr}')
        for item in entries:
            dll = item.dll.decode('ascii').lower()
            for symbol in item.imports:
                result[dll].add(symbol.name.decode('ascii') if symbol.name else f'#{symbol.ordinal}')
    if addon and not result:
        raise ValueError('原生模块导入表为空')
    return result


def check(path, symbols):
    modules = {}
    with tarfile.open(path, 'r:gz') as archive:
        for entry in archive:
            name = entry.name.lower()
            if not name.endswith(('.node', '.dll')):
                continue
            if not entry.isfile() or name in modules or (name == ADDON and entry.name != ADDON):
                raise ValueError(f'非法或重复的原生文件：{entry.name}')
            with archive.extractfile(entry) as src:
                magic = src.read(2)
                if name.endswith('.node') and not name.startswith('package/native/snapkit-win32-') and magic != b'MZ':
                    continue  # 同包中的 Mach-O / ELF
                modules[name] = imports(magic + src.read(), name == ADDON)
    if ADDON not in modules:
        raise ValueError(f'缺少 {ADDON}')
    errors = []
    for name, deps in modules.items():
        print(f'{name}（{len(deps)} 个导入）：{", ".join(sorted(deps))}')
        for dll in sorted(deps):
            if system_dll(dll):
                missing = deps[dll] - symbols.get(dll, set())
                if missing:
                    errors.append(f'{name} -> {dll} 不在 17763 基线：{", ".join(sorted(missing))}')
                continue
            # 同目录配套 DLL 必须也通过上述检查；禁止用随包 VC 运行库掩盖 /MD 回归。
            if (dll.startswith(('vcruntime', 'msvcp', 'msvcr', 'concrt', 'vcomp', 'vccorlib'))
                    or not re.fullmatch(r'[a-z0-9_+.-]+\.dll', dll)
                    or str(PurePosixPath(name).parent / dll) not in modules):
                errors.append(f'{name} -> {dll}')
    if errors:
        raise ValueError('发现外部运行库或未审查依赖：' + '；'.join(errors))


if __name__ == '__main__':
    if len(sys.argv) != 3:
        raise SystemExit('用法：python3 scripts/check-windows-pe.py 包名.tgz sdk17763.nupkg')
    try:
        check(sys.argv[1], baseline(sys.argv[2]))
    except (ValueError, pefile.PEFormatError, tarfile.TarError) as error:
        raise SystemExit(f'Windows PE 检查失败：{error}')
