'use strict'
// 只有手动实验室任务使用。标签不能作为系统版本证据，必须核对真实宿主。
const assert = require('node:assert/strict')
const os = require('node:os')
const {execFileSync} = require('node:child_process')
const lab = process.env.DESKTOP_LAB
console.log(lab, process.platform, process.arch, os.release())
if (process.platform === 'darwin') {
  assert.equal(lab, 'macos13-' + process.arch)
  const version = execFileSync('sw_vers', ['-productVersion'], {encoding:'utf8'}).trim()
  assert.match(version, /^13\.0(?:\.\d+)?$/, '必须使用 macOS 13.0.x 基线')
  assert.equal(process.versions.node.split('.')[0], '22', 'macOS 13.0 验收使用原生 Node 22')
  // Rosetta 下 uname 和 process.arch 都可能报告 x86_64。hw.optional.arm64 检查硬件能力。
  const arm = execFileSync('/usr/sbin/sysctl', ['-in', 'hw.optional.arm64'], {encoding:'utf8'}).trim()
  const translated = execFileSync('/usr/sbin/sysctl', ['-in', 'sysctl.proc_translated'], {encoding:'utf8'}).trim()
  assert.notEqual(translated, '1', '不能用 Rosetta 代替原生 Intel')
  assert.equal(process.arch, arm === '1' ? 'arm64' : 'x64')
} else {
  assert.equal(process.platform, 'win32')
  assert.equal(process.arch, 'x64')
  const native = execFileSync('powershell.exe', ['-NoProfile', '-Command',
    '(Get-CimInstance Win32_Processor | Select-Object -First 1).Architecture'], {encoding:'utf8'})
  assert.equal(native.trim(), '9', '只接受原生 x64 处理器，不接受 ARM64 仿真')
  assert.match(os.release(), /^10\.0\./)
  const build = Number(os.release().split('.')[2])
  const info = JSON.parse(execFileSync('powershell.exe', ['-NoProfile', '-Command',
    "Get-ItemProperty 'HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion' | Select-Object EditionID,InstallationType | ConvertTo-Json -Compress"], {encoding:'utf8'}))
  assert.equal(info.InstallationType, 'Client')
  if (lab === 'win11-x64') assert(build >= 22000)
  else if (lab === 'win10-22h2') assert.equal(build, 19045)
  else {
    assert(['win10-1809','win10-ltsc2019'].includes(lab))
    assert.equal(build, 17763)
    assert.equal(/^(IoT)?EnterpriseS(N)?$/.test(info.EditionID), lab === 'win10-ltsc2019')
  }
}
