'use strict'
const { randomUUID } = require('node:crypto')
const { join } = require('node:path')
const { pathToFileURL } = require('node:url')
const { readFile } = require('node:fs/promises')
const { openRecording, movieResponse } = require('./source.cjs')
const { createExport, extension } = require('./export.cjs')

// 预览只借用源文件。关闭、保存、执行宿主动作是三种不同结果；不在这里删除原片。
async function preview(video, { signal, locale='zh-CN', actionLabel } = {}) {
  if (!['zh-CN','en-US'].includes(locale) || (signal !== undefined && !(signal instanceof AbortSignal)) ||
      (actionLabel !== undefined && (typeof actionLabel !== 'string' || !actionLabel.trim() || actionLabel.length>32))) {
    throw new Error('INVALID_ARGUMENT')
  }
  if (signal?.aborted) return null
  const { app, BrowserWindow, dialog, screen } = require('electron')
  if (!app.isReady()) throw new Error('UNAVAILABLE')
  // 在首个 await 前固定源信息，不能让宿主复用结果对象改变本次导出范围。
  video = Object.freeze({...video})
  const source = await openRecording(video)
  const stop = new AbortController()
  const zh = locale === 'zh-CN'
  const page = join(__dirname,'index.html')
  const uri = pathToFileURL(page).href
  const clip = pathToFileURL(join(__dirname,'clip.mp4')).href
  let win, session, task, pending, saved = false, result = null, failure, choosing = false
  let end, exportAbort
  const finished = new Promise(resolve => { end = resolve })
  function close() {
    stop.abort()
    exportAbort?.abort()
    if (win && !win.isDestroyed()) win.destroy()
    end()
  }
  async function reset() {
    const writer = task
    task = undefined
    exportAbort = undefined
    await writer?.discard()
  }
  async function invoke(op, arg) {
    if (op === 'save' && !task) {
      const ext = extension(arg)
      choosing = true
      const choice = await dialog.showSaveDialog(win, {
        title: zh ? '保存录屏到本地' : 'Save recording',
        defaultPath:join(app.getPath('videos'), 'SnapKit-' + Date.now() + '.' + ext),
        filters:[{name:ext.toUpperCase(),extensions:[ext]}],
      }).finally(()=>{choosing=false})
      if (choice.canceled || !choice.filePath || stop.signal.aborted) return {status:'cancelled'}
      exportAbort = new AbortController()
      task = await createExport(source,video,choice.filePath,arg,exportAbort.signal)
      if (arg !== 'h264') return {status:'encode',decoder:source.decoder,count:source.frames.length}
    } else if (op === 'next' && task) {
      return {status:'frames',packets:await task.advance(arg,false)}
    } else if (op === 'done' && task) {
      await task.advance(arg,true)
    } else if (op === 'cancel-export') {
      await reset()
      return {status:'cancelled'}
    } else {
      throw new Error('INVALID_ARGUMENT')
    }
    await task.publish()
    saved = true
    await reset()
    return {status:'saved'}
  }
  try {
    if (signal?.aborted) return null
    const {width, height} = screen.getPrimaryDisplay().workAreaSize
    win = new BrowserWindow({
      title:zh?'录屏预览':'Recording preview', show:false, autoHideMenuBar:true,
      width:Math.min(width,860), height:Math.min(height,680), minWidth:Math.min(width,540), minHeight:Math.min(height,400),
      backgroundColor:'#191a1f',
      webPreferences:{preload:join(__dirname,'preload.cjs'),sandbox:true,contextIsolation:true,nodeIntegration:false,
        webSecurity:true,partition:'snapkit-preview-'+randomUUID(),backgroundThrottling:false},
    })
    const wc = win.webContents
    session = wc.session
    session.setPermissionRequestHandler((_wc,_kind,cb)=>cb(false))
    session.setPermissionCheckHandler(()=>false)
    session.on('will-download', event=>event.preventDefault())
    // 仅替换这个非持久窗口的 file 处理。标准协议支持媒体拖动和尾部 moov，
    // 无需宿主在 app.ready 之前注册全局特权协议。其他本地文件一律不可访问。
    const assets = new Map(['index.html','preview.css','preview.js'].map((name,i)=>{
      const file = join(__dirname,name)
      return [pathToFileURL(file).href,{file,type:['text/html','text/css','text/javascript'][i]}]
    }))
    session.protocol.handle('file', async req=>{
      const asset = assets.get(req.url)
      if (asset) return new Response(await readFile(asset.file),{headers:{'Content-Type':asset.type+'; charset=utf-8','Cache-Control':'no-store'}})
      if (req.url!==clip || req.method!=='GET' || stop.signal.aborted) return new Response(null,{status:404})
      return movieResponse(source.file,video.sizeBytes,req.headers.get('range'))
    })
    wc.setWindowOpenHandler(()=>({action:'deny'}))
    wc.on('will-navigate',event=>event.preventDefault())
    wc.on('will-attach-webview',event=>event.preventDefault())
    wc.once('render-process-gone',()=>{ failure = new Error('UNAVAILABLE');close() })
    win.once('closed',close)
    signal?.addEventListener('abort',close,{once:true})
    // 只对当前 WebContents 的顶层本地页面开放。没有全局 IPC，也没有任意路径或命令接口。
    wc.ipc.handle('snapkit:preview', async (event, op, arg)=>{
      if (stop.signal.aborted || event.senderFrame!==wc.mainFrame || event.senderFrame.url!==uri) return {status:'error'}
      if (op==='info') {
        const { width, height, durationMs, sizeBytes } = video
        return { width, height, durationMs, sizeBytes, clip, locale, actionLabel, decoder:source.decoder }
      }
      if (op==='close') {close();return}
      // 同步或封装期间也必须接受取消；只有正在写入的调用结束后才可清理文件。
      if (op==='interrupt') {
        exportAbort?.abort()
        return {status:'cancelled'}
      }
      if (pending) return {status:'busy'}
      if (op==='action' && actionLabel && !task) {result='action';close();return}
      pending = invoke(op,arg).catch(async error=>{
        const cancelled = exportAbort?.signal.aborted && error.name==='AbortError'
        await reset().catch(()=>{})
        if (cancelled) return {status:'cancelled'}
        const code = error.code==='EEXIST' || error.message==='EXISTS' ? 'exists' : error.message==='EXTENSION' ? 'extension' : 'error'
        return {status:code}
      })
      try { return await pending } finally { pending = undefined }
    })
    await win.loadFile(page)
    if (!stop.signal.aborted) { win.show();win.focus() }
    await finished
    // link 已发出时不能回滚。必须先等待其实际结果，再向宿主报告保存状态。
    if (!choosing) await pending
    if (failure) throw failure
    return signal?.aborted ? null : result || (saved ? 'saved' : null)
  } catch (err) {
    if (signal?.aborted) return null
    throw err
  } finally {
    signal?.removeEventListener('abort',close)
    close()
    session?.protocol.unhandle('file')
    // 关闭对话框时不阻塞宿主退出。未返回的路径选择请求会在上方检查撤销信号。
    if (!choosing) await pending
    await reset().finally(()=>source.file.close())
  }
}
module.exports = { preview }
