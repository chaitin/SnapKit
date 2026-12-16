const {app, dialog, nativeImage} = require('electron')
const {snapkit} = require('@chaitin/snapkit')
const {setTimeout: delay} = require('node:timers/promises')

app.once('before-quit', () => snapkit.cancel())
app.whenReady().then(async () => {
  const { response } = await dialog.showMessageBox({
    type: 'question', title: 'SnapKit', message: '在本应用内试一次截图？',
    detail: '拖选并按 Enter 确认。仅检查返回的 PNG 尺寸，不写文件、不改剪贴板。',
    buttons: ['开始框选', '退出'], cancelId: 1,
  })
  if (response !== 0) return
  await snapkit.init()
  const bytes = await snapkit.capture({output: 'png'})
  if (!bytes) {
    // 钉图成功也不返回 PNG。示例不能在用户关闭置顶窗口前退出。
    while (snapkit.hasPins()) await delay(100)
    return
  }
  const image = nativeImage.createFromBuffer(bytes)
  if (image.isEmpty()) throw new Error('PNG 解码失败')
  const {width,height} = image.getSize()
  await dialog.showMessageBox({title: 'SnapKit', message: '已收到 ' + width + ' × ' + height + ' 像素的 PNG'})
}).catch(error => {
  dialog.showErrorBox('SnapKit', '截图未完成：' + (error.code || error.message))
}).finally(() => app.quit())
