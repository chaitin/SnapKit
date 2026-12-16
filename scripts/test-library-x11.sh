#!/bin/sh
# 在临时测试目录中使用独立 Xvfb，测试不依赖现有 SnapKit 服务。
set -eu
unset WAYLAND_DISPLAY WAYLAND_SOCKET DBUS_SESSION_BUS_ADDRESS
export XDG_RUNTIME_DIR="$(mktemp -d)" XDG_SESSION_TYPE=x11
xvfb-run -a -s '-screen 0 1920x1080x24' python3 -u - <<'PY'
import pathlib,subprocess as sp,struct,shutil,os
assert not shutil.which('snapkit') and not shutil.which('snapkit-agent')
p = sp.Popen(['node','consumer.mjs'],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
for mode in ['png','esc','file','duplicate','copy']:
    status=p.stdout.readline().strip()
    print(status)
    assert status==f'就绪 {p.pid} {mode}',status
    win=sp.check_output(['xdotool','search','--sync','--onlyvisible','--name','SnapKit'],timeout=8).splitlines()[0]
    def act(*args):sp.run(['xdotool',*args],check=True,timeout=5)
    assert int(sp.check_output(['xdotool','getwindowpid',win]))==p.pid
    assert not list(pathlib.Path(os.environ['XDG_RUNTIME_DIR']).glob('snapkit-*/service.sock'))
    act('windowfocus','--sync',win)
    if mode=='esc':act('key','Escape');continue
    act('mousemove','100','100','mousedown','1','mousemove','350','240','mouseup','1')
    if mode=='file':
        act('key','5','mousemove','125','125','mousedown','1','mousemove','260','180','mouseup','1')
    act('key','Return')
assert p.stdout.readline().strip()=='已复制'
data=sp.check_output(['xclip','-selection','clipboard','-out','-target','image/png'],timeout=5)
assert struct.unpack('>II',data[16:24])==(250,140)
p.stdin.write('ok\n');p.stdin.flush()
assert p.stdout.readline().strip()=='完成'
assert p.wait(timeout=6)==0
print('单一 Node 进程：ESM、CommonJS、并发隔离、取消、PNG、画笔、保存、拒绝覆盖、剪贴板与退出通过')
PY
