#!/bin/sh
set -eu
# 每个样本在全新的虚拟显示器中运行。测试位于用户桌面之外，不请求真实录屏权限。
unset WAYLAND_DISPLAY WAYLAND_SOCKET DBUS_SESSION_BUS_ADDRESS
export XDG_SESSION_TYPE=x11
python3 -u - "${1:-/usr/bin/snapkit}" "${2:-30}" <<'PY'
import math, statistics, subprocess as sp, sys, tempfile, os

sample = r'''
import re, subprocess as sp, sys
client=sp.Popen([sys.argv[1], 'capture', '--stdout', '--timings'],stdout=sp.PIPE,stderr=sp.PIPE)
try:
    win=sp.check_output(['xdotool','search','--onlyvisible','--sync','--name','SnapKit'],timeout=8).splitlines()[0]
    sp.run(['xdotool','windowfocus','--sync',win],check=True,timeout=4)
    sp.run(['xdotool','mousemove','100','80','mousedown','1','mousemove','340','270','mouseup','1'],check=True,timeout=4)
    sp.run(['xdotool','key','Return'],check=True,timeout=4)
    data,err=client.communicate(timeout=8)
    assert client.returncode==0 and data[:8]==b'\x89PNG\r\n\x1a\n' and int.from_bytes(data[16:20],'big')==240 and int.from_bytes(data[20:24],'big')==190
    def stamp(name):return int(re.search(rb'stage='+name+rb' us=(\d+)',err).group(1))
    print(int(re.search(rb'agent=(\d+)',err).group(1)),stamp(b'connected'),stamp(b'input_ready'),stamp(b'delivered')-stamp(b'confirmed'))
finally:
    if client.poll() is None: client.stdout.close()
'''
results=[]
count=int(sys.argv[2])
assert 1<=count<=100
for i in range(count):
    with tempfile.TemporaryDirectory() as runtime:
        result=sp.run(['xvfb-run','-a','-s','-screen 0 1920x1080x24','python3','-c',sample,sys.argv[1]],
                      capture_output=True,env=dict(os.environ,XDG_RUNTIME_DIR=runtime),timeout=35)
        if result.returncode!=0:
            print('失败样本',i+1,'退出码',result.returncode,file=sys.stderr)
            continue
        results.append(tuple(map(int,result.stdout.split())))
print('1920×1080 Xvfb 进程冷启动：成功',len(results),'失败',count-len(results),'独立进程',len({row[0] for row in results}))
if results:
    for column,stage in enumerate(['连接就绪','内部可输入','确认到完成'],1):
        values=sorted(row[column] for row in results)
        print(stage,'P50',statistics.median(values),'μs，P95',values[math.ceil(.95*len(values))-1],'μs')
assert len({row[0] for row in results})==len(results)==count
PY
