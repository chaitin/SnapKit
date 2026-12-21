'use strict'
// 用 Electron 运行此脚本。FFmpeg 仅生成/验证测试色块，SDK 运行时不调用外部程序。
const {app, dialog} = require('electron')
const assert = require('node:assert/strict')
const {execFileSync} = require('node:child_process')
const {once} = require('node:events')
const fs = require('node:fs')
const {tmpdir} = require('node:os')
const {join} = require('node:path')
const {snapkit} = require('../packages/snapkit/index.cjs')
const dir = fs.mkdtempSync(join(tmpdir(),'snapkit-preview-test-'))
const motion = {name:'source.mp4',width:1920,height:1080,durationMs:4000,frames:100}
const still = {name:'静止 5 秒.mp4',width:322,height:182,durationMs:5000,frames:1}
const profile = join(dir,'profile')
fs.mkdirSync(profile)
app.setPath('userData',profile)
app.dock?.hide()
app.on('window-all-closed',()=>{})
let stage = '启动'
const guard = setTimeout(()=>{console.error('预览超时：'+stage);app.exit(2)},180000)
let selected
// 只替换测试进程自己的选址，点击、读写和转码走正式实现。
dialog.showSaveDialog = async () => ({canceled:!selected,filePath:selected})
function result({name,width,height,durationMs}) {
  const path = join(dir,name)
  return {path,sizeBytes:fs.statSync(path).size,width,height,durationMs,reason:'stopped'}
}
async function open(options, clip=motion) {
  stage = '打开预览及定位播放：'+clip.name
  const created = once(app,'browser-window-created')
  const done = snapkit.previewRecording(result(clip),options)
  const [,win] = await Promise.race([created,done.then(()=>{throw new Error('预览提前结束')})])
  win.show = () => {}
  await once(win.webContents,'did-finish-load')
  const js = code=>win.webContents.executeJavaScript(code)
  const meta = await js('('+(async () => {
    const video=document.querySelector('video')
    const save=document.getElementById('save')
    if (save.disabled) await new Promise(resolve=>{
      const observer=new MutationObserver(()=>{if (!save.disabled) {observer.disconnect();resolve()}})
      observer.observe(save,{attributes:true})
    })
    if (video.error) throw new Error('预览未加载')
    if (!video.videoWidth) await new Promise((resolve,reject)=>{video.onloadeddata=resolve;video.onerror=reject})
    await new Promise((resolve,reject)=>{video.onseeked=resolve;video.onerror=reject;video.currentTime=2.4})
    return [video.videoWidth,video.videoHeight,Math.round(video.duration*1000),Math.round(video.currentTime*1000),
      document.getElementById('action').hidden,typeof window.require]
  }).toString()+')()')
  assert.deepEqual(meta,[clip.width,clip.height,clip.durationMs,2400,!options.actionLabel,'undefined'])
  async function save(codec, name, cancel=false) {
    stage = '导出 '+codec+'：'+(name || '取消选址')
    selected = name && join(dir,name)
    return js('('+(async (id,cancel)=>{
      const el=name=>document.getElementById(name)
      function choose(name,value) {
        const select=el(name)
        if (select.disabled) throw Error('选项不可用：'+name)
        select.value=value
        if (select.value!==value) throw Error('缺少选项：'+value)
        select.dispatchEvent(new Event('change',{bubbles:true}))
      }
      choose('codec',id)
      const expected=id==='h264'?'mp4':'webm'
      if (el('format').value!==expected) throw Error('文件格式未联动')
      // 真正切到另一种容器后再返回，不能只重放当前选项的 change。
      choose('format',expected==='mp4'?'webm':'mp4')
      if ((el('codec').value==='h264')!==(expected==='webm')) throw Error('编码未联动')
      choose('format',expected)
      if (el('codec').value!==id) throw Error('丢失已选编码')
      if (cancel) {
        const button=el('cancel-export')
        const listener=new MutationObserver(()=>{if (!button.hidden) {listener.disconnect();button.click()}})
        listener.observe(button,{attributes:true})
      }
      const save=el('save')
      if (save.disabled) throw Error('保存按钮不可用')
      save.click()
      if (!save.disabled || !el('action').disabled) throw Error('保存时仍可重复操作')
      await new Promise(resolve=>{
        const observer=new MutationObserver(()=>{if (!save.disabled) {observer.disconnect();resolve()}})
        observer.observe(save,{attributes:true,attributeFilter:['disabled']})
      })
      return el('notice').dataset.kind
    }).toString()+')('+JSON.stringify(codec)+','+JSON.stringify(cancel)+')')
  }
  return {win,done,js,save}
}

async function checkDropdowns({win,js}) {
  stage='检查格式和编码下拉菜单'
  const wc=win.webContents
  const key = async keyCode => {
    for (const type of ['keyDown','keyUp']) wc.sendInputEvent({type,keyCode})
    await js('new Promise(resolve=>requestAnimationFrame(()=>resolve(true)))')
  }
  // 收起时只显示选中值，原片信息按需打开；本地设置不能包含宿主动作。
  const details = await js('('+(function(){
    const el=id=>document.getElementById(id)
    const group=el('save').closest('[role="group"]')
    const named=['format','codec','info','close'].every(id=>el(id).getAttribute('aria-label'))
    const localOnly=group.contains(el('format')) && group.contains(el('codec')) && !group.contains(el('action'))
    const height=document.querySelector('video').clientHeight
    el('info').click()
    return [!!named,localOnly,el('notice').textContent,el('details').matches(':popover-open'),
      height===document.querySelector('video').clientHeight]
  }).toString()+')()')
  assert.deepEqual(details,[true,true,'',true,true])
  await key('Escape')
  assert.ok(!win.isDestroyed())
  assert.equal(await js('document.getElementById("details").matches(":popover-open")'),false)
  for (const id of ['format','codec']) {
    // 在测试窗口内给予一次用户手势，验证真实弹层，不用模拟的 change 代替。
    const state=await wc.executeJavaScript('('+(function(id){
      const field=document.getElementById(id)
      field.showPicker()
      const fits=[...field.options].every(option=>{
        const box=option.getBoundingClientRect()
        return option.dataset.note && box.height>=32 && box.left>=0 && box.right<=innerWidth+1 &&
          box.top>=0 && box.bottom<=innerHeight+1 && option.scrollWidth<=option.clientWidth+1
      })
      return [field.matches(':open'),fits,field.value]
    }).toString()+')('+JSON.stringify(id)+')',true)
    assert.deepEqual(state,[true,true,id==='format'?'mp4':'h264'])
    await key('Escape')
    assert.ok(!win.isDestroyed())
    assert.equal(await js('document.querySelector("select:open")===null'),true)
  }
}
const ffmpeg = args=>execFileSync('ffmpeg',['-nostdin','-loglevel','error','-xerror',...args],{timeout:30000,windowsHide:true})
function fixture(name, source, limit) {
  ffmpeg(['-f','lavfi','-i',source,...limit,'-an','-c:v','libx264','-profile:v','baseline',
    '-preset','ultrafast','-bf','0','-video_track_timescale','1000',join(dir,name)])
}
async function verifyExport(window, clip, codec) {
  const name='另存 '+clip.frames+'-'+codec+(codec==='h264'?'.mp4':'.webm')
  assert.equal(await window.save(codec,name),'saved')
  const file=join(dir,name)
  if (codec==='h264') assert.deepEqual(fs.readFileSync(file),fs.readFileSync(join(dir,clip.name)))
  const entries='stream=codec_type,codec_name,width,height,nb_read_frames:format=format_name,duration:packet=pts_time,duration_time'
  const parsed=JSON.parse(execFileSync('ffprobe',['-v','error','-count_frames','-show_entries',entries,'-of','json',file],{timeout:30000,windowsHide:true}))
  assert.equal(parsed.streams.length,1)
  const [v]=parsed.streams
  assert.equal(v.codec_type,'video')
  assert.ok(parsed.format.format_name.split(',').includes(codec==='h264'?'mp4':'webm'))
  assert.deepEqual([v.codec_name,v.width,v.height,Number(v.nb_read_frames),Math.round(Number(parsed.format.duration)*1000)],
    [codec,clip.width,clip.height,clip.frames,clip.durationMs])
  // 不能仅凭容器总时长判定成功：还要检查每帧起点及最后一帧的实际持续时间。
  const step = clip.durationMs / clip.frames
  assert.equal(parsed.packets.length, clip.frames)
  for (const [i, packet] of parsed.packets.entries()) {
    assert.equal(Math.round(Number(packet.pts_time)*1000), i*step)
    assert.equal(Math.round(Number(packet.duration_time)*1000), step)
  }
  ffmpeg(['-i',file,'-f','null','-'])
  console.log('已核验',name,clip.width+'×'+clip.height,clip.durationMs+' ms')
}
async function check() {
  console.log('录屏预览验证',process.platform,process.arch,'Electron',process.versions.electron)
  stage='生成合成视频'
  fixture(motion.name,'testsrc2=size=1920x1080:rate=25',['-t','4'])
  // 静止画面只含一个持续五秒的样本，不得按默认帧率缩成 1/30 秒。
  fixture(still.name,'color=c=blue:s=322x182:r=1/5',['-frames:v','1'])
  const a = await open({actionLabel:'去发送'})
  await checkDropdowns(a)
  await assert.rejects(snapkit.previewRecording(result(motion)),{code:'BUSY'})
  assert.equal(await a.save('h264',null),'')
  assert.equal(await a.save('h264',motion.name),'error')
  assert.equal(await a.save('vp9','wrong.mp4'),'error')
  assert.ok(!fs.existsSync(join(dir,'wrong.mp4')))
  assert.equal(await a.save('vp9','cancel.webm',true),'')
  assert.ok(!fs.existsSync(join(dir,'cancel.webm')))
  for (const codec of ['h264','vp8','vp9']) await verifyExport(a,motion,codec)
  stage='交还宿主'
  await a.js('document.getElementById("action").click()').catch(()=>{})
  assert.equal(await a.done,'action')
  const local = await open({locale:'en-US'},still)
  await checkDropdowns(local)
  for (const codec of ['h264','vp8','vp9']) await verifyExport(local,still,codec)
  local.win.close()
  assert.equal(await local.done,'saved')
  assert.ok(fs.existsSync(join(dir,still.name)))
  const controller = new AbortController()
  const b = await open({signal:controller.signal,locale:'en-US'})
  controller.abort()
  assert.equal(await b.done,null)
  assert.ok(b.win.isDestroyed())
  assert.ok(fs.existsSync(join(dir,motion.name)))
  assert.ok(!fs.readdirSync(dir).some(n=>n.endsWith('.part')))
  console.log('预览、拖动、取消、原片导出、VP8/VP9 转码、宿主动作与撤销通过')
}
app.whenReady().then(check).then(()=>0,err=>{console.error(err);return 1}).then(code=>{
  clearTimeout(guard)
  // 某些平台的 Electron 退出前仍持有 profile；先移除全部合成媒体。
  for (const name of fs.readdirSync(dir)) {
    if (name!=='profile') fs.rmSync(join(dir,name),{force:true})
  }
  fs.rm(dir,{force:true,recursive:true,maxRetries:3},()=>app.exit(code))
})
