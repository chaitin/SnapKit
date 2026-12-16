import { execFile } from 'node:child_process'
import { isAbsolute } from 'node:path'
import { promisify } from 'node:util'

const exec = promisify(execFile)

/** 只在主进程构造。verify 由产品提供，验证安装位置和预期的发布者，不能来自渲染进程。 */
export function createSnapKit({ cli, enabled, verify, legacyCapture }) {
  if (!isAbsolute(cli) || typeof verify !== 'function') throw new Error('需要可信安装路径及签名校验')
  let active = null
  let closed = false
  const options = { windowsHide: true, encoding: 'buffer', maxBuffer: 64 * 1024 * 1024 }

  async function compatible(signal) {
    if (!enabled) return false
    try {
      if (!(await verify(cli))) return false
      if (signal.aborted) return false
      const result = await exec(cli, ['version', '--json'], { ...options, signal, timeout: 3000, maxBuffer: 16384 })
      return JSON.parse(result.stdout.toString('utf8')).protocol === 1
    } catch (error) {
      if (signal.aborted || error.code === 'ENOENT') return false
      throw new Error('无法确认 SnapKit 版本')
    }
  }

  async function capture(mode = 'clipboard') {
    if (closed) return null
    if (active) throw Object.assign(new Error('已有截图正在进行'), {code: 3})
    if (!['clipboard', 'stdout'].includes(mode)) throw new Error('无效的结果去向')
    const controller = new AbortController()
    active = controller
    try {
      const available = await compatible(controller.signal)
      if (controller.signal.aborted) return null
      if (!available) {
        if (mode === 'clipboard' && legacyCapture) return await legacyCapture()
        throw new Error('未安装兼容的 SnapKit')
      }
      // 发出 capture 之后，任何失败都不能再自动启动旧版或重发。
      let result
      try {
        result = await exec(cli, ['capture', '--' + mode], { ...options, signal: controller.signal })
      } catch (error) {
        if (error.code === 1 || error.name === 'AbortError') return null
        const reason = { 3: '已有截图正在进行', 4: '请为 SnapKit 允许屏幕录制', 5: '系统截图服务不可用',
          6: '无法抓取当前画面', 7: '截图输出失败', 8: '截图连接中断', 9: '请统一 SnapKit 版本' }
        throw Object.assign(new Error(reason[error.code] || '截图失败'), { code: error.code })
      }
      if (mode === 'clipboard' || controller.signal.aborted) return null
      const bytes = result.stdout
      if (bytes.length < 45 || bytes.subarray(0, 8).toString('hex') !== '89504e470d0a1a0a' ||
          bytes.subarray(-8).toString('hex') !== '49454e44ae426082') throw new Error('不完整的 PNG')
      const pixels = bytes.readUInt32BE(16) * bytes.readUInt32BE(20)
      if (!pixels || pixels > 32000000) throw new Error('图片尺寸越界')
      return bytes
    } finally {
      active = null
    }
  }
  return {
    async capture() { await capture('clipboard') },
    capturePng: () => capture('stdout'),
    cancel() { active?.abort() },
    close() { closed = true; active?.abort() },
  }
}
