const {app, dialog, nativeImage} = require('electron')
const {snapkit} = require('@chaitin/snapkit')
const {setTimeout: delay} = require('node:timers/promises')
const {join} = require('node:path')
const {mkdtemp, rm, rmdir} = require('node:fs/promises')
const controller = new AbortController()

let pendingVideo, quitting = false
app.on('window-all-closed', () => {}) // 由下方 finally 在临时原片清理完成后退出。
app.on('before-quit', event => {
  if (!pendingVideo) { snapkit.cancel(); return }
  event.preventDefault()
  if (quitting) return
  quitting = true
  controller.abort()
  // 保持主事件循环，直到原生面板关闭、临时文件已清理或已完成保存。
  // 下方的 finally 在等待结束后重新发起退出。
})
app.whenReady().then(async () => {
  const recording = snapkit.capabilities?.().recording === true
  const buttons = recording ? ['截图', '录屏', '退出'] : ['截图', '退出']
  const { response } = await dialog.showMessageBox({
    type: 'question', title: 'SnapKit', message: '选择要试用的功能',
    detail: recording ? '截图仅检查尺寸。录屏结束后可预览并另存为 MP4 或 WebM，不上传。' : '拖选并按 Enter 确认，仅检查 PNG 尺寸。',
    buttons, cancelId: buttons.length-1,
  })
  if (response === buttons.length-1) return
  await snapkit.init()
  if (response === 1) {
    pendingVideo = (async () => {
      const dir = await mkdtemp(join(app.getPath('temp'),'snapkit-recording-'))
      const path = join(dir,'original.mp4')
      let video
      try {
        const signal = controller.signal
        video = await snapkit.record({path,signal})
        if (video && !signal.aborted) {
          try {
            await snapkit.previewRecording(video,{signal})
          } catch (error) {
            if (signal.aborted) throw error
            // 预览异常不能让刚录好的唯一原片消失。明确告知用户恢复位置。
            video = null
            dialog.showErrorBox('SnapKit','预览失败，MP4 原片已保留在：' + path)
          }
        }
      } finally {
        if (video) await rm(path,{force:true})
        // 用户可能将副本另存到了同一目录，绝不递归清理。
        await rmdir(dir).catch(error=>{
          if (!['ENOENT','ENOTEMPTY','EEXIST'].includes(error.code)) throw error
        })
      }
    })()
    await pendingVideo.finally(() => { pendingVideo = undefined })
    return
  }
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
  dialog.showErrorBox('SnapKit', '操作未完成：' + (error.code || error.message))
}).finally(() => app.quit())
