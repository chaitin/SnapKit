#!/bin/sh
# 在独立 Xvfb 上操作录屏界面，绝不连接调用者的真实显示器。
set -eu
binary=${1:?请传入已编译的 library 示例路径}
unset WAYLAND_DISPLAY WAYLAND_SOCKET DBUS_SESSION_BUS_ADDRESS
export XDG_SESSION_TYPE=x11 XDG_RUNTIME_DIR="$(mktemp -d)"
trap 'rmdir "$XDG_RUNTIME_DIR" 2>/dev/null || true' EXIT
xvfb-run -a -s '-screen 0 1024x768x24' dbus-run-session -- /usr/bin/python3 -u - "$binary" <<'PY'
import json, os, subprocess as sp, sys, tempfile, threading
from pathlib import Path
import dbus, dbus.service, dbus.mainloop.glib
from gi.repository import GLib

# 私有 D-Bus 中模拟锁屏和服务掉线，绝不联系真实桌面的 logind。
os.environ['DBUS_SYSTEM_BUS_ADDRESS']=os.environ['DBUS_SESSION_BUS_ADDRESS']
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus=dbus.SessionBus()
service='org.freedesktop.ScreenSaver'
class ScreenSaver(dbus.service.Object):
    @dbus.service.method(service,in_signature='',out_signature='b')
    def GetActive(self):return False
    @dbus.service.signal(service,signature='b')
    def ActiveChanged(self,active):pass

def act(*args):
    return sp.check_output(['xdotool',*args],timeout=15)

with tempfile.TemporaryDirectory() as work:
    # 没有可信监测源时，选择器不应出现，更不能开始取屏。
    negative=sp.run([sys.argv[1],'record',str(Path(work)/'no-monitor.mp4')],capture_output=True,timeout=10)
    assert negative.returncode and b'Unavailable' in negative.stderr,negative.stderr
    print('无锁屏监测时拒绝录制 通过')
    name=dbus.service.BusName(service,bus=bus,do_not_queue=True)
    watcher=ScreenSaver(name,'/org/freedesktop/ScreenSaver')
    loop=GLib.MainLoop()
    threading.Thread(target=loop.run,daemon=True).start()
    for mode in ['countdown','limit','cancel','stop','discard','doubleclick','tall','conflict','lock','offline']:
        path=Path(work)/(mode+'.mp4')
        cmd=[sys.argv[1],'record',str(path)]
        if mode=='limit':cmd.append('1300')
        p=sp.Popen(cmd,stdout=sp.PIPE,text=True)
        try:
            win=act('search','--onlyvisible','--sync','--name','SnapKit').splitlines()[0]
            act('windowfocus','--sync',win)
            if mode=='tall':act('mousemove','100','10','mousedown','1','mousemove','421','760','mouseup','1')
            else:act('mousemove','100','100','mousedown','1','mousemove','421','341','mouseup','1')
            if mode=='cancel':act('key','Escape')
            elif mode=='countdown':
                act('key','Return')
                current=act('search','--onlyvisible','--sync','--name','SnapKit Countdown').splitlines()[0]
                act('windowfocus','--sync',current,'key','Escape')
            else:
                act('key','Return')
                bar=act('search','--onlyvisible','--sync','--name','SnapKit Recording').splitlines()[0]
                # 按浮条实际宽高换算逻辑位置；原“放弃”位置在确认态必须变为“继续录制”。
                geom=dict(line.split('=',1) for line in act('getwindowgeometry','--shell',bar).decode().splitlines())
                def press(x,*args):
                    act('mousemove','--window',bar,str(round(x*int(geom['WIDTH'])/336)),str(int(geom['HEIGHT'])//2),'click',*args,'1')
                assert not path.exists()
                if mode=='conflict':path.write_bytes(b'keep')
                if mode!='limit':
                    # 等待可观察的首帧事件，不按机器快慢猜测录制起点。
                    import select
                    assert select.select([p.stdout],[],[],12)[0] and p.stdout.readline().strip()=='正在录制'
                    for i in range(10):act('mousemove',str(120+i*12),'170')
                    if mode=='lock':
                        watcher.ActiveChanged(True);watcher.ActiveChanged(False);bus.flush()
                    elif mode=='offline':bus.release_name(service)
                    elif mode in ('discard','doubleclick','tall'):
                        if mode=='doubleclick':
                            press(296,'--repeat','2','--delay','10')
                            # 同一位置重复单击不能丢弃，仍可正常结束并保存。
                            act('search','--sync','--onlyvisible','--name','SnapKit Recording')
                        else:
                            press(296)
                            act('search','--sync','--onlyvisible','--name','SnapKit Confirm Discard')
                        press(204)
                    else:press(204)
            output=p.communicate(timeout=18)[0]
            if mode=='conflict':assert p.returncode and path.read_bytes()==b'keep'
            elif mode in ('cancel','countdown','discard','tall','lock','offline'):assert not p.returncode and not path.exists()
            else:
                assert not p.returncode and path.is_file(),output
                info=json.loads(sp.check_output(['ffprobe','-v','error','-of','json','-show_streams',path]))
                video,=info['streams']
                assert (video['codec_name'],video['width'],video['height'])==('h264',322,242),video
                if mode=='limit':assert abs(float(video['duration'])-1.3)<0.05,video
                sp.run(['ffmpeg','-v','error','-xerror','-i',path,'-f','null','-'],check=True,timeout=12)
            assert not list(Path(work).glob('*.part'))
            print(mode,'通过',flush=True)
        finally:
            if p.poll() is None:p.kill();p.wait()
PY
