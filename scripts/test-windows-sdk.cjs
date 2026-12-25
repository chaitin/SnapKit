'use strict'
// 复制到从最终 tgz 安装的空项目根目录。仅显式传 --capture 时进行真实桌面交互。
const assert = require('node:assert/strict')
const role = process.argv[2]
assert(['--node', '--electron', '--utility'].includes(role), '请指定 --node 或 --electron')
if (role === '--node') {
  assert(!process.versions.electron, 'Node 验收必须由 node 启动')
} else {
  assert(!process.env.ELECTRON_RUN_AS_NODE, 'Electron 验收不允许 ELECTRON_RUN_AS_NODE')
  assert(process.versions.electron)
  assert.equal(process.type, role === '--electron' ? 'browser' : 'utility')
  if (role === '--utility') assert(process.parentPort, '缺少 utilityProcess IPC 端口')
}
const interactive = process.argv.includes('--capture')
const timeout = interactive ? 180000 : 60000

async function verify() {
  assert.equal(process.platform, 'win32')
  assert.equal(process.arch, 'x64')
  const {snapkit, version} = require('@chaitin/snapkit')
  assert.equal((await import('@chaitin/snapkit')).snapkit, snapkit)
  // SDK 在首次使用时才加载 .node，单独 require JS 不足以验证 DLL。
  const {recording} = snapkit.capabilities()
  assert.equal(typeof recording, 'boolean')
  // 1809 / LTSC 2019 支持截图，但系统无法可靠排除录屏浮层。
  if (Number(require('node:os').release().split('.')[2]) < 19041) assert.equal(recording, false)
  console.log(process.type || 'node', process.version, version, '原生模块已加载')
  await snapkit.init()
  assert.equal(snapkit.cancel(), false)
  console.log('初始化通过')
  if (!interactive) return
  console.log('请框选、添加标注并确认；第二次出现选区时按 Esc。')
  const png = await snapkit.capture({output:'png'})
  assert(Buffer.isBuffer(png) && png.length > 24, '没有返回 PNG')
  assert.equal(png.subarray(0, 8).toString('hex'), '89504e470d0a1a0a')
  assert(png.readUInt32BE(16) > 0 && png.readUInt32BE(20) > 0)
  assert.equal(await snapkit.capture({output:'png'}), null)
  console.log('PNG 返回及取消通过')
}

if (role === '--electron') {
  const {app, utilityProcess} = require('electron')
  app.whenReady().then(() => {
    const child = utilityProcess.fork(__filename, interactive ? ['--utility', '--capture'] : ['--utility'])
    const timer = setTimeout(() => { child.kill(); app.exit(2) }, timeout)
    let passed = false
    child.on('message', message => {
      if (message !== 'ok') return
      passed = true
      child.postMessage('ack')
    })
    child.on('exit', code => {
      clearTimeout(timer)
      if (!passed || code !== 0) console.error('utilityProcess 验证失败，退出码', code)
      app.exit(passed && code === 0 ? 0 : 1)
    })
  }).catch(error => { console.error(error); app.exit(1) })
} else {
  const timer = setTimeout(() => { console.error('SDK 验证超时'); process.exit(2) }, timeout)
  verify().then(() => {
    if (role === '--node') return clearTimeout(timer)
    // 等待主进程收到结果再退出，不能把提前退出且状态为 0 的子进程算作通过。
    process.parentPort.on('message', ({data}) => { if (data === 'ack') process.exit(0) })
    process.parentPort.postMessage('ok')
  }).catch(error => {
    console.error(error)
    clearTimeout(timer)
    process.exitCode = 1
  })
}
