'use strict'
const byId = id => document.getElementById(id)
const video = document.querySelector('video')
const progress = document.querySelector('progress')
const format = byId('format'), codec = byId('codec'), save = byId('save')
const action = byId('action'), cancel = byId('cancel-export'), closeButton = byId('close')
const notice = byId('notice')
const details = byId('details')
closeButton.onclick = () => window.recording.close()
function nameControl(control, name) {
  control.title = name
  control.setAttribute('aria-label', name)
}
let dismissNotice
function show(message='',kind='') {
  clearTimeout(dismissNotice)
  notice.textContent=message
  notice.dataset.kind=kind
  if (kind==='saved') dismissNotice=setTimeout(()=>show(),2500)
}
async function init() {
  const meta = await window.recording.info()
  const tr = (zh,en) => meta.locale==='zh-CN' ? zh : en
  document.documentElement.lang = meta.locale
  document.title = tr('录屏预览','Recording preview')
  const time = Math.floor(meta.durationMs / 1000)
  const two = n => String(n).padStart(2,'0')
  byId('duration').textContent = two(Math.floor(time/60))+':'+two(time%60)+'.'+Math.floor(meta.durationMs%1000/100)
  byId('size').textContent = meta.width+' × '+meta.height
  byId('bytes').textContent = meta.sizeBytes < 1048576 ? Math.ceil(meta.sizeBytes/1024)+' KiB' : (meta.sizeBytes/1048576).toFixed(1)+' MiB'
  byId('summary').textContent = byId('size').textContent+'  ·  '+byId('bytes').textContent
  byId('source-key').textContent = tr('原片','Original')
  byId('size-key').textContent = tr('分辨率','Resolution')
  byId('duration-key').textContent = tr('时长','Duration')
  byId('bytes-key').textContent = tr('大小','File size')
  byId('audio-key').textContent = tr('音轨','Audio')
  byId('audio').textContent = tr('无','None')
  nameControl(byId('info'),tr('原片信息','Recording details'))
  nameControl(closeButton,tr('关闭预览','Close preview'))
  nameControl(format,tr('文件格式','Format'))
  nameControl(codec,tr('视频编码','Video codec'))
  document.querySelector('.options').setAttribute('aria-label',tr('本地导出','Local export'))
  byId('save-text').textContent = tr('保存到本地','Save as…')
  cancel.textContent = tr('取消导出','Cancel export')
  if (meta.actionLabel) {
    action.hidden=false
    byId('action-text').textContent=meta.actionLabel
    const source=tr('使用 MP4 原片','Uses the original MP4')
    action.title=meta.actionLabel+' · '+source
    action.setAttribute('aria-description',source)
    action.onclick=()=>window.recording.action()
  }
  video.onerror = () => {
    byId('play-error').hidden=false
    byId('play-error').textContent=tr('当前环境无法播放预览，仍可保存原片。','Playback unavailable. You can still save the original.')
  }
  video.src=meta.clip
  function addChoice(select,id,title,note) {
    const option = new Option(title,id)
    option.dataset.note = note
    option.setAttribute('aria-label',title+' · '+note)
    select.add(option)
  }
  addChoice(format,'mp4','MP4',tr('原片 · 不转码','Original · No conversion'))
  if (meta.codecs.length) addChoice(format,'webm','WebM',tr('适合网页播放','For web playback'))
  // 两个选择器都能作为入口，始终联动到有效组合。切换回 WebM 时保留上次的编码。
  let webCodec=meta.codecs[0]
  addChoice(codec,'h264','H.264',tr('兼容性好','Widely compatible'))
  for (const id of meta.codecs) {
    const note = id==='vp9' ? tr('压缩率更高','Better compression') : tr('编码更快','Faster encoding')
    addChoice(codec,id,id.toUpperCase(),note)
  }
  format.disabled=codec.disabled=!meta.codecs.length
  format.onchange=()=>{
    codec.value=format.value==='mp4'?'h264':webCodec
    show()
  }
  codec.onchange=()=>{
    if (codec.value!=='h264') webCodec=codec.value
    format.value=codec.value==='h264'?'mp4':'webm'
    show()
  }
  if (!meta.codecs.length) {
    const unavailable = tr('当前环境只支持保存 MP4 原片','Only the original MP4 is available')
    format.title=codec.title=unavailable
    format.setAttribute('aria-description',unavailable)
    codec.setAttribute('aria-description',unavailable)
  }
  save.disabled=false
  cancel.onclick=()=>{window.recording.cancelExport();cancel.disabled=true}
  save.onclick=async()=>{
    if (save.disabled) return
    video.pause()
    if (details.matches(':popover-open')) details.hidePopover()
    format.disabled=codec.disabled=action.disabled=save.disabled=true
    show()
    try {
      const status=await window.recording.save(codec.value,percent=>{
        progress.hidden=cancel.hidden=false
        progress.value=percent
        show(tr('转码中 ','Encoding ')+percent+'%','encoding')
      })
      if (status==='saved') {
        show(tr('已保存到本地','Saved locally'),'saved')
      } else if (status==='cancelled') show()
      else if (status==='exists') show(tr('文件已存在，请换一个文件名。','File exists. Choose another name.'),'error')
      else if (status==='extension') show(tr('扩展名与文件格式不符，请重新选择。','Choose a matching file extension.'),'error')
      else show(tr('导出失败，请重试或保存 MP4 原片。','Export failed. Retry or save the original MP4.'),'error')
    } finally {
      save.disabled=action.disabled=cancel.disabled=false
      format.disabled=codec.disabled=!meta.codecs.length
      progress.hidden=cancel.hidden=true
    }
  }
  window.addEventListener('keydown',event=>{
    if (event.key!=='Escape' || event.repeat || event.defaultPrevented || save.disabled || document.fullscreenElement) return
    // 菜单展开时先交给浏览器收起，避免同时退出预览。
    if (details.matches(':popover-open') || (CSS.supports('selector(select:open)') && document.querySelector('select:open'))) return
    window.recording.close()
  })
}
init().catch(()=>show('无法加载预览 / Unable to load preview','error'))
