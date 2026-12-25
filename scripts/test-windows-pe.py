#!/usr/bin/env python3
"""用实际成品和 17763 导入库验证门禁；不加载、改写或执行 Windows 模块。"""
import runpy
import sys
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import pefile

checker = runpy.run_path(str(Path(__file__).with_name('check-windows-pe.py')))
package, sdk = sys.argv[1:]
baseline = checker['baseline'](sdk)
checker['check'](package, baseline)


class NewAPI(pefile.PE):
    def parse_data_directories(self, *args, **kwargs):
        result = super().parse_data_directories(*args, **kwargs)
        entry = SimpleNamespace(dll=b'KERNEL32.dll', imports=[SimpleNamespace(name=api)])
        setattr(self, table, getattr(self, table, []) + [entry])
        return result


api = b'SetProcessDynamicEHContinuationTargets'  # 20348 起可用
for table in ('DIRECTORY_ENTRY_IMPORT', 'DIRECTORY_ENTRY_DELAY_IMPORT'):
    with patch.object(pefile, 'PE', NewAPI):
        try:
            checker['check'](package, baseline)
        except ValueError as error:
            if api.decode() not in str(error):
                raise
        else:
            raise SystemExit(f'{table}: 未拦截超过 Windows 1809 基线的系统函数')
print('已拦截新系统函数的直接和延迟导入')
