// 主进程模块。仅在 app.whenReady() 后调用，不注册全局快捷键或对渲染进程开放任意参数。
import { app, powerMonitor } from 'electron'
import { createSnapKit } from '@chaitin/snapkit'

export function createScreenshotProvider(actions = {}, features = {}) {
  if (!app.isReady()) throw new Error('请先等待 Electron 就绪')
  const kit = createSnapKit()
  const cancel = () => kit.cancel()
  let closed = false
  function close() {
    if (closed) return
    closed = true
    kit.cancel()
    powerMonitor.off('lock-screen', cancel)
    powerMonitor.off('suspend', cancel)
    app.off('before-quit', close)
  }
  powerMonitor.on('lock-screen', cancel)
  powerMonitor.on('suspend', cancel)
  app.once('before-quit', close)
  return {
    init: () => kit.init(),
    // 复用原有按钮和快捷键；保持 Promise<void> 行为。
    async capture() {
      if (!closed) await kit.capture({ output: 'clipboard', actions, features })
    },
    async capturePng(signal) {
      if (closed) return null
      return kit.capture({ output: 'png', signal, actions, features })
    },
    cancel, close,
  }
}
