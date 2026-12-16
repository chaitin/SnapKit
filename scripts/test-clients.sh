#!/bin/sh
set -eu
# 仅在专属 Xvfb + 私有 D-Bus 会话内创建测试用屏保服务，绝不操作用户当前桌面。
unset WAYLAND_DISPLAY WAYLAND_SOCKET DBUS_SESSION_BUS_ADDRESS
export XDG_RUNTIME_DIR="$(mktemp -d)"
export XDG_SESSION_TYPE=x11
xvfb-run -a -s '-screen 0 1280x720x24' dbus-run-session -- /usr/bin/python3 -u - <<'PY'
import os, socket, struct, subprocess as sp, pathlib, json
import dbus, dbus.service, dbus.mainloop.glib

dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
name = dbus.service.BusName('org.freedesktop.ScreenSaver', bus=bus, do_not_queue=True)
class ScreenSaver(dbus.service.Object):
    @dbus.service.signal('org.freedesktop.ScreenSaver',signature='b')
    def ActiveChanged(self, active): pass
watcher = ScreenSaver(name, '/org/freedesktop/ScreenSaver')
cli='/usr/bin/snapkit'

def run(*args, **kw):return sp.run(args,capture_output=True,timeout=12,**kw)
def key(*args):run('xdotool',*args,check=True)
def focus():
    w=run('timeout','7s','xdotool','search','--onlyvisible','--sync','--name','SnapKit',check=True)
    key('windowfocus','--sync',w.stdout.splitlines()[0])

def capture():
    return sp.Popen([cli,'capture','--stdout','--timings'],stdout=sp.PIPE,stderr=sp.PIPE)

warm = run(cli,'warmup','--timings',check=True)
agent = int(warm.stderr.split(b'agent=')[1].splitlines()[0])
program = """
import {createSnapKit} from './examples/electron/snapkit.mjs'
const app=createSnapKit({cli:'/usr/bin/snapkit',enabled:true,verify:async()=>true})
const bytes=await app.capturePng()
if(bytes)process.stdout.write(bytes)
"""
a=sp.Popen(['node','--input-type=module','-e',program],stdout=sp.PIPE,stderr=sp.PIPE)
focus()
b=run(cli,'capture','--clipboard')
assert b.returncode==3 and not b.stdout,b.stderr
key('mousemove','80','80','mousedown','1','mousemove','280','210','mouseup','1','key','Return')
png,err=a.communicate(timeout=8)
assert a.returncode==0 and struct.unpack('>II',png[16:24])==(200,130),err
print('Node 发起、Python 竞争：只向原宿主返回 200×130 PNG')

active=capture();focus()
watcher.ActiveChanged(True);bus.flush()
data,err=active.communicate(timeout=6)
assert active.returncode==1 and not data,err
blocked=run(cli,'capture','--stdout')
assert blocked.returncode==1 and not blocked.stdout,blocked.stderr
print('模拟屏保锁定：当前会话已撤销，锁定期间不接受截图')
watcher.ActiveChanged(False);bus.flush()

def raw_capture():
    sock=socket.socket(socket.AF_UNIX);sock.settimeout(5)
    sock.connect(str(next(pathlib.Path(os.environ['XDG_RUNTIME_DIR']).glob('snapkit-*/service.sock'))))
    data=json.dumps(dict(v=1,id=17,op='capture',target='stdout',timings=False)).encode()
    sock.sendall(struct.pack('>I',len(data))+data)
    length=struct.unpack('>I',sock.recv(4))[0]
    assert json.loads(sock.recv(length))['status']=='ACCEPTED'
    return sock
sock=raw_capture();focus();sock.close()
# 在 X 服务器上等待撤销原窗口，原连接断开后不能向后续连接重发结果。
win=run('xdotool','search','--onlyvisible','--name','SnapKit')
if win.returncode==0:
    run('timeout','5s','xprop','-spy','-id',win.stdout.splitlines()[0],'WM_NAME')
assert run('xdotool','search','--onlyvisible','--name','SnapKit').returncode==1
next_job=capture();focus();key('key','Escape')
data,err=next_job.communicate(timeout=8)
assert next_job.returncode==1 and not data,err
assert int(err.split(b'agent=')[1].splitlines()[0])==agent
print('断连窗口已撤销，同一实例可重新请求且不恢复旧画面')
PY
