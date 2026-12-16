#!/bin/sh
# 只运行在新建的 Xvfb 桌面，不读取用户的现有显示器。
set -eu
unset WAYLAND_DISPLAY WAYLAND_SOCKET
export XDG_SESSION_TYPE=x11
export XDG_RUNTIME_DIR="$(mktemp -d)"
xvfb-run -a -s '-screen 0 1920x1080x24' python3 -u - "${1:-target/release/snapkit}" <<'PY'
import concurrent.futures, struct, subprocess as sp, sys, tempfile, pathlib, os, statistics, re
cli = sys.argv[1]

def run(*args, **kw):
    return sp.run(args, capture_output=True, timeout=12, **kw)

def warm(i):
    result = run(cli, 'warmup', '--timings')
    assert result.returncode == 0, result.stderr
    return result.stderr.split(b'agent=')[1].splitlines()[0]

with concurrent.futures.ThreadPoolExecutor(2) as pool:
    agents = set(pool.map(warm, [1, 2]))
    assert len(agents) == 1
    agent = int(agents.pop())
print('并发预热共享同一实例')

def start(*target):
    proc = sp.Popen([cli, 'capture', *target, '--timings'], stdout=sp.PIPE, stderr=sp.PIPE)
    window = run('timeout','8s','xdotool','search','--onlyvisible','--sync','--pid',str(agent),'--name','SnapKit')
    if window.returncode != 0:
        if proc.poll() is not None: print(proc.returncode, proc.stderr.read().decode())
        raise RuntimeError('截图窗口未就绪')
    run('xdotool','windowfocus','--sync',window.stdout.splitlines()[0].decode(),check=True)
    return proc

def drag(x1, y1, x2, y2):
    run('xdotool','mousemove','--sync',x1,y1,'mousedown','1','mousemove','--sync',x2,y2,'mouseup','1',check=True)
    run('xdotool','key','Return',check=True)

a = start('--stdout')
b = run(cli, 'capture', '--clipboard')
assert b.returncode == 3 and not b.stdout, b.stderr
drag('100','100','350','240')
png, trace = a.communicate(timeout=8)
assert a.returncode == 0 and png.startswith(b'\x89PNG') and struct.unpack('>II',png[16:24]) == (250,140), trace
print('第二个产品返回 BUSY，原连接收到 250×140 PNG')
c = start('--clipboard')
run('xdotool','key','Escape',check=True)
data, err = c.communicate(timeout=8)
assert c.returncode == 1 and not data, err
print('取消不交付图片')
d = start('--clipboard')
drag('400','300','100','100')
data, err = d.communicate(timeout=8)
assert d.returncode == 0 and not data, err
copied = run('xclip','-selection','clipboard','-out','-target','image/png',check=True).stdout
assert struct.unpack('>II',copied[16:24]) == (300,200)
print('反向框选后 CLI 退出仍可粘贴')
with tempfile.TemporaryDirectory() as directory:
    path = pathlib.Path(directory) / '截图 01.png'
    f = start('--output', str(path))
    run('xdotool','key','Escape', check=True)
    assert not f.communicate(timeout=8)[0] and f.returncode == 1 and not path.exists()
    f = start('--output', str(path))
    run('xdotool','mousemove','50','60','mousedown','1','mousemove','350','260','mouseup','1',check=True)
    for key in ['2','3','4','5','7','8']:
        run('xdotool','key',key,'mousemove','90','100','mousedown','1','mousemove','205','180','mouseup','1',check=True)
    run('xdotool','key','6','mousemove','225','85','click','1','type','Snap',check=True)
    run('xdotool','key','Return','key','ctrl+z','key','ctrl+y','key','Return',check=True)
    data,err=f.communicate(timeout=10)
    assert not data and f.returncode==0,err
    image=path.read_bytes()
    assert struct.unpack('>II',image[16:24])==(300,200)
    f=start('--output',str(path))
    drag('50','50','100','100')
    data, err = f.communicate(timeout=8)
    assert not data and f.returncode==7 and path.read_bytes()==image, err
    assert b'stage=confirmed ' in err and b'OUTPUT_FAILED' in err
    assert list(path.parent.iterdir())==[path]
    print('标注、撤销重做、文件确认、取消与拒绝覆盖通过')

def resources():
    proc = pathlib.Path('/proc') / str(agent)
    fds = len(list((proc / 'fd').iterdir()))
    info = (proc / 'status').read_text()
    rss = int(re.search(r'VmRSS:\s+(\d+)',info).group(1))
    threads = int(re.search(r'Threads:\s+(\d+)',info).group(1))
    windows = run('xdotool','search','--pid',str(agent),'--name','SnapKit').stdout.splitlines()
    return fds, len(windows), threads, rss

samples=[]
snapshots=[]
for i in range(int(os.environ.get('SNAPKIT_TEST_ROUNDS','0'))):
    proc=start('--stdout')
    if i%2: run('xdotool','key','Escape',check=True)
    else: drag('10','20','320','260')
    data,err=proc.communicate(timeout=10)
    assert proc.returncode==i%2 and bool(data)==(i%2==0), err
    assert int(err.split(b'agent=')[1].splitlines()[0])==agent
    if i%2==0: assert struct.unpack('>II',data[16:24])==(310,240)
    if (i+1)%10==0: snapshots.append(resources())
    samples.append(int(re.search(rb'stage=input_ready us=(\d+)',err).group(1)))
if samples:
    print('每 10 次空闲快照（文件描述符、窗口、线程、RSS KiB）',snapshots)
    if len(snapshots)>=3:
        assert max(s[1] for s in snapshots)==0
        assert max(s[0] for s in snapshots)<=snapshots[0][0]+4
    samples.sort()
    print('1920×1080 Xvfb 内部 input_ready（不等同屏幕可见）',len(samples),'次，P50',statistics.median(samples),'μs，P95',samples[(95*len(samples)+99)//100-1],'μs')
PY
