'use strict'
const { test } = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const vm = require('node:vm')

// 只模拟原生完成消息，不启动桌面会话或访问真实剪贴板。
function client(captureWithActions, runtime = {}) {
  const module = {}
  const addon = { version: () => require('./package.json').version, apiVersion: () => runtime.apiVersion ?? 5, Engine: class {
    recordingAvailable() { return true }
    beginRecording(options) { return runtime.begin(options) }
    init() { return runtime.init?.() }
    cancel() { return false }
    captureWithActions(...args) { return captureWithActions(...args) }
    hasPins() { return runtime.hasPins?.() }
    pumpEvents() { return runtime.pumpEvents?.() }
  } }
  vm.runInNewContext(fs.readFileSync(require.resolve('./index.cjs'), 'utf8'), {
    module, __dirname, process: {platform: 'darwin', versions: runtime.versions ?? {electron:'test'}}, Buffer, AbortSignal,
    clearInterval: runtime.clearInterval ?? clearInterval, setInterval: runtime.setInterval ?? setInterval,
    require: id => id.endsWith('.node') ? addon : require(id),
  })
  return module.exports.snapkit
}

test('相同版本号的旧接口不能静默接入', async () => {
  const kit = client(assert.fail, {apiVersion: 3})
  await assert.rejects(kit.init(), {code:'INCOMPATIBLE'})
  await assert.rejects(kit.capture(), {code:'INCOMPATIBLE'})
})

test('并发预热合并，拒绝后允许下一次预热', async () => {
  let attempts = 0, reject
  const kit = client(assert.fail, {init() {
    if (++attempts === 1) return new Promise((_, fail) => { reject = fail })
    return Promise.resolve()
  }})
  const a = kit.init(), b = kit.init()
  assert.equal(attempts, 1)
  reject(new Error('UNAVAILABLE'))
  await Promise.all([a, b].map(p => assert.rejects(p, {code:'UNAVAILABLE'})))
  await kit.init()
  assert.equal(attempts, 2)
})

test('普通 Node 保持钉图事件循环，关闭最后一张后清理定时器', async () => {
  const timers = new Set()
  let opened = true, pumped = 0
  const kit = client(async () => ({action:'handled'}), {
    versions: {}, hasPins: () => opened, pumpEvents: () => { pumped++ },
    setInterval(fn) { timers.add(fn); return fn }, clearInterval(fn) { timers.delete(fn) },
  })
  assert.equal(await kit.capture(), null)
  assert.equal(kit.hasPins(), true)
  assert.equal(timers.size, 1)
  const [tick] = timers
  tick()
  assert.equal(pumped, 1)
  opened = false
  tick()
  assert.equal(kit.hasPins(), false)
  assert.equal(timers.size, 0)
})

test('只把选区交给本次注册并点击的操作',async () => {
  for (const action of ['ocr','translate','share']) {
    const data = Buffer.from('sample')
    const kit = client(async (mode,path,names) => {
      assert.equal(mode,'clipboard')
      assert.equal(path,undefined)
      assert.equal(names.join(','),action)
      return {action,data}
    })
    let calls=0
    const actions = {[action]: async png => { assert.equal(png,data); calls++ }}
    const pending=kit.capture({output:'clipboard',actions})
    actions[action]=() => assert.fail('不应使用后续更改的回调')
    assert.equal(await pending,null)
    assert.equal(calls,1)
  }
})

test('未授权操作、无效配置、取消及本地处理不触发回调',async () => {
  const kit=client(async () => ({action:'share', data: Buffer.alloc(1)}))
  await assert.rejects(kit.capture({actions:{unknown(){}}}),{code:'INVALID_ARGUMENT'})
  await assert.rejects(kit.capture({actions:{ocr:true}}),{code:'INVALID_ARGUMENT'})
  await assert.rejects(kit.capture({actions:{ocr:assert.fail}}),{code:'INCOMPATIBLE'})
  assert.equal(await kit.capture({signal:AbortSignal.abort()}),null)
  assert.equal(await client(async()=>({action:'handled'})).capture({output:'clipboard'}),null)
})

test('正常输出与回调错误互不混淆',async () => {
  const data=Buffer.from('png')
  assert.equal(await client(async()=>({data})).capture(),data)
  assert.equal(await client(async()=>({})).capture({output:'clipboard'}),true)
  const kit = client(async()=>({action:'ocr',data}))
  await assert.rejects(kit.capture({actions:{ocr(){throw new Error('识别失败')}}}),/识别失败/)
})
test('本地工具默认保留，只传递当次关闭的工具，不影响回调或指定文件输出', async () => {
  const calls = []
  const kit = client(async (mode, path, actions, tooltips, locale, disabled) => {
    calls.push([mode, [...actions], [...disabled]])
    return mode === 'png' ? {data:Buffer.from('png')} : {}
  })
  await kit.capture()
  await kit.capture({actions:{ocr(){}}, features:{pin:true, scroll:true, saveAs:false}})
  await kit.capture({features:{pin:false,scroll:false}})
  assert.equal(await kit.capture({output:'file',path:require('node:path').resolve('test.png'),features:{saveAs:false}}), true)
  await kit.capture()
  assert.deepEqual(calls, [['png',[],[]], ['png',['ocr'],['saveAs']], ['png',[],['pin','scroll']], ['file',[],['saveAs']], ['png',[],[]]])
  for (const features of [null, [], 'pin', {pin:1}, {saveAs:'false'}, {ocr:true}, {unknown:true}]) {
    await assert.rejects(kit.capture({features}), {code:'INVALID_ARGUMENT'})
  }
  assert.equal(calls.length, 5)
})
test('工具提示默认关闭且语言设置仅对当前请求生效',async () => {
  const seen = []
  const kit = client(async (mode,path,names,tooltips,locale) => {
    seen.push([tooltips,locale])
    return {data:Buffer.from('png')}
  })
  await kit.capture()
  await kit.capture({tooltips:true,locale:'en-US'})
  await kit.capture({tooltips:true,locale:'zh-CN'})
  await kit.capture()
  assert.deepEqual(seen,[[false,'zh-CN'],[true,'en-US'],[true,'zh-CN'],[false,'zh-CN']])
  await assert.rejects(kit.capture({tooltips:'true'}),{code:'INVALID_ARGUMENT'})
  await assert.rejects(kit.capture({locale:'unknown'}),{code:'INVALID_ARGUMENT'})
})

test('放大镜默认开启，按次关闭不影响后续请求，取色后不再输出图片或触发动作', async () => {
  const seen = []
  const kit = client(async (mode, path, actions, tooltips, locale, disabled, magnifier) => {
    seen.push([magnifier, tooltips])
    return magnifier ? {action: 'handled'} : {data: Buffer.from('png')}
  })
  assert.equal(await kit.capture(), null)
  assert.equal(await kit.capture({magnifier: true, actions: {share: assert.fail}}), null)
  assert.equal(await kit.capture({output: 'clipboard', tooltips: true, locale: 'zh-CN'}), null)
  assert(Buffer.isBuffer(await kit.capture({magnifier: false, tooltips: true})))
  assert.equal(await kit.capture(), null)
  for (const magnifier of [null, 1, 'true', {}]) {
    await assert.rejects(kit.capture({magnifier}), {code: 'INVALID_ARGUMENT'})
  }
  assert.deepEqual(seen, [[true,false],[true,false],[true,true],[false,true],[true,false]])
})
const clip = {path:'/tmp/snapkit-demo.mp4'}
test('录屏仅接受静音 MP4 参数，预取消和非法参数不启动原生调用', async () => {
  const kit = client(assert.fail, {begin:assert.fail})
  assert.equal(kit.capabilities().recording, true)
  for (const bad of [undefined, {}, {path:'tmp.mp4'}, {path:'/tmp/test.mov'},
    {...clip, microphone:true}, {...clip,systemAudio:true}, {...clip,cursor:1},
    {...clip,maxDurationMs:999}, {...clip,countdownSec:4}, {...clip,mode:'window'}]) {
    await assert.rejects(kit.record(bad), {code:'INVALID_ARGUMENT'})
  }
  assert.equal(await kit.startRecording({...clip,signal:AbortSignal.abort()}),null)
})

test('录屏互斥、用户结束与宿主结束只交付一次，结束后可立即截图',async () => {
  let done, stops=0
  const kit=client(() => ({data:Buffer.of(1)}), {begin(opts) {
    assert.equal(opts.mode,'region'); assert.equal(opts.cursor,true); assert.equal(opts.countdownSec,3)
    return {
      started:()=>true,
      finish:()=>new Promise(resolve=>{done=resolve}),
      stop(){stops++;done({...clip,reason:'stopped'})},cancel:assert.fail,
    }
  }})
  const pending=kit.startRecording(clip)
  await assert.rejects(kit.capture(), {code:'BUSY'})
  await assert.rejects(kit.record(clip), {code:'BUSY'})
  assert.equal(kit.cancel(),false)
  const session=await pending
  assert.equal(session.finished,session.stop())
  assert.equal((await session.finished).reason,'stopped')
  assert.equal(stops,1)
  assert.deepEqual(await kit.capture(),Buffer.of(1))
  const next=kit.record(clip)
  done({...clip,reason:'limit'})
  assert.equal((await next).reason,'limit')
})

test('首帧前撤销返回 null，迟到信号不会影响下一次录制，错误可区分',async () => {
  let aborts=0,fail
  const kit=client(assert.fail,{begin(){return {
    started:()=>false,
    finish:()=>new Promise((_,reject)=>{fail=reject}),
    cancel(){aborts++;fail(new Error('CANCELLED'))},
  }}})
  const controller=new AbortController()
  const pending=kit.startRecording({...clip,signal:controller.signal})
  controller.abort()
  assert.equal(await pending,null)
  assert.equal(aborts,1)
  const failed=kit.record(clip)
  fail(new Error('OUTPUT_FAILED'))
  await assert.rejects(failed,{code:'OUTPUT_FAILED'})
})

test('截图期间不能开始录屏，快速到限仍能取回同一个结果',async()=>{
  let end
  const kit=client(()=>new Promise(resolve=>{end=resolve}),{begin:()=>({
    started:()=>true,finish:async()=>({...clip,reason:'limit'}),cancel:assert.fail,
  })})
  const first=kit.capture()
  await assert.rejects(kit.startRecording(clip),{code:'BUSY'})
  end({data:Buffer.of(1)}); await first
  const session=await kit.startRecording(clip)
  assert.equal((await session.finished).reason,'limit')
})
test('首帧后快速失败仍通过 finished 通知已开始的录屏',async()=>{
  const kit=client(assert.fail,{begin:()=>({
    started:()=>true,finish:async()=>{throw new Error('OUTPUT_FAILED')},cancel:assert.fail,
  })})
  const session=await kit.startRecording(clip)
  await assert.rejects(session.finished,{code:'OUTPUT_FAILED'})
})

test('普通 Node 不创建窗口，录屏预览与保存均为显式操作', async () => {
  const { snapkit } = require('./index.cjs')
  await assert.rejects(snapkit.previewRecording({}),{code:'UNAVAILABLE'})
  assert.equal(typeof snapkit.startRecording,'function')
})

test('本地导出不覆盖文件、拒绝错配扩展名、取消不留半成品', async t => {
  const {createExport,extension} = require('./preview/export.cjs')
  const {movieResponse} = require('./preview/source.cjs')
  const {join} = require('node:path')
  const {tmpdir} = require('node:os')
  const f = fs.promises, dir = await f.mkdtemp(join(tmpdir(),'snapkit-export-'))
  t.after(()=>f.rm(dir,{recursive:true,force:true}))
  const input = join(dir,'input.mp4'), target = join(dir,'output.mp4')
  const bytes = Buffer.from('synthetic-mp4')
  await f.writeFile(input,bytes)
  const source = {file:await f.open(input,'r')}
  t.after(()=>source.file.close())
  const video = {sizeBytes:bytes.length}
  const controller = new AbortController()
  const save = (path,codec='h264')=>createExport(source,video,path,codec,controller.signal)
  assert.equal(extension('vp8'),'webm')
  assert.equal(extension('vp9'),'webm')
  assert.throws(()=>extension('other'), /INVALID_ARGUMENT/)
  await assert.rejects(save(input), /EXISTS/)
  await assert.rejects(save(target,'vp8'), /EXTENSION/)
  const copy = await save(join(dir,'output'))
  await copy.publish()
  await copy.discard()
  assert.deepEqual(await f.readFile(target),bytes)
  const conflict = join(dir,'conflict.mp4')
  const racing = await save(conflict)
  await f.writeFile(conflict,'keep')
  await assert.rejects(racing.publish(),{code:'EEXIST'})
  await racing.discard()
  assert.equal(await f.readFile(conflict,'utf8'),'keep')
  const cancelled = await save(join(dir,'cancel.mp4'))
  controller.abort()
  await assert.rejects(cancelled.publish(),{name:'AbortError'})
  await cancelled.discard()
  assert.deepEqual((await f.readdir(dir)).sort(),['conflict.mp4','input.mp4','output.mp4'])
  const range = movieResponse(source.file,bytes.length,'bytes=2-5')
  assert.equal(range.status,206)
  assert.equal(range.headers.get('content-range'),'bytes 2-5/'+bytes.length)
  assert.deepEqual(Buffer.from(await range.arrayBuffer()),bytes.subarray(2,6))
  assert.equal(movieResponse(source.file,bytes.length,'bytes=100-').status,416)
})

// 不启动 Electron：用可控的文件提交点覆盖窗口关闭和 WebM 最后一批数据的竞争。
function deferred() {
  let resolve
  const promise = new Promise(r=>{resolve=r})
  return {promise,resolve}
}
function loadPreview(name, modules, globals={}) {
  const module = {exports:{}}
  const file = require.resolve('./preview/'+name)
  vm.runInNewContext(fs.readFileSync(file,'utf8'), {
    module, __dirname:require('node:path').dirname(file), Buffer, Uint8Array, AbortController, AbortSignal,
    require: id=>modules[id] ?? require(id), ...globals,
  })
  return module.exports
}
async function previewHarness() {
  const {EventEmitter} = require('node:events')
  const shown=deferred(), syncing=deferred(), resume=deferred(), linking=deferred(), commit=deferred()
  const state = {bytes:0, published:false, syncing, resume, linking, commit}
  const io = {
    open: async()=>({
      sync:async()=>{syncing.resolve();await resume.promise},close:async()=>{},
      stat:async()=>({size:state.bytes}),
    }),
    lstat: async()=>{throw Object.assign(new Error(),{code:'ENOENT'})},
    link: async()=>{linking.resolve();await commit.promise;state.published=true},
    unlink:async()=>{},
  }
  const source = {
    read:async(_,at,n)=>Buffer.alloc(n),
    openRecording:async video=>({file:{close:async()=>{},stat:async()=>({size:8192})},video,frames:[],batch:async()=>[]}),
  }
  const exp=loadPreview('export.cjs',{'node:fs/promises':io,'./source.cjs':source,
    './webm.cjs':{write:async(_,data)=>{state.bytes+=data.length},webm:async()=>({finish:async()=>{}})}})
  class Window extends EventEmitter {
    constructor() {
      super()
      state.close=()=>this.destroy()
      this.webContents=Object.assign(new EventEmitter(),{
        session:Object.assign(new EventEmitter(),{protocol:{handle(){},unhandle(){}},setPermissionRequestHandler(){},setPermissionCheckHandler(){}}),
        setWindowOpenHandler(){},ipc:{handle:(_,callback)=>{
          state.invoke=(op,arg)=>callback({senderFrame:this.webContents.mainFrame},op,arg)
        }},
      })
    }
    async loadFile(path){this.webContents.mainFrame={url:require('node:url').pathToFileURL(path).href}}
    show(){shown.resolve()}
    focus(){}
    isDestroyed(){return !!this.closed}
    destroy(){this.closed=true;this.emit('closed')}
  }
  const {preview}=loadPreview('main.cjs',{'./source.cjs':source,'./export.cjs':exp,electron:{
    app:{isReady:()=>true,getPath:()=>__dirname},dialog:{showSaveDialog:async()=>({filePath:require('node:path').join(__dirname,'mock-export')})},
    screen:{getPrimaryDisplay:()=>({workAreaSize:{width:1000,height:900}})},BrowserWindow:Window,
  }})
  state.video={sizeBytes:8192,width:128,height:128,durationMs:1000}
  state.result=preview(state.video)
  await shown.promise
  return state
}
test('保存原片不依赖宿主随后修改的结果对象',async()=>{
  const h=await previewHarness()
  h.video.sizeBytes=1
  h.resume.resolve();h.commit.resolve()
  assert.equal((await h.invoke('save','h264')).status,'saved')
  h.close();await h.result
  assert.equal(h.bytes,8192)
})
test('提交已经发出时关闭预览，按最终落盘结果返回 saved',async()=>{
  const h=await previewHarness()
  h.resume.resolve()
  const save=h.invoke('save','h264')
  await h.linking.promise
  h.close();await Promise.resolve();h.commit.resolve()
  assert.equal((await save).status,'saved')
  assert.equal(await h.result,'saved')
})
test('WebM 封装完成、磁盘同步未完成时仍可取消，之后可以重新导出',async()=>{
  const h=await previewHarness()
  let bridge
  class Codec {configure(){} close(){} flush(){}}
  loadPreview('preload.cjs',{electron:{
    contextBridge:{exposeInMainWorld:(_,api)=>{bridge=api}},ipcRenderer:{invoke:(_,op,arg)=>h.invoke(op,arg)},
  }},{VideoEncoder:Codec,VideoDecoder:Codec})
  h.commit.resolve()
  const saving=bridge.save('vp8',()=>{})
  await h.syncing.promise
  bridge.cancelExport();h.resume.resolve()
  assert.equal(await saving,'cancelled')
  assert.equal(h.published,false)
  assert.equal(await bridge.save('h264',()=>{}),'saved')
  h.close();assert.equal(await h.result,'saved')
})

// 示例也必须遵守原片所有权：只删除自己创建的文件，不递归删除用户另存的副本。
for (const fail of [false,true]) {
  test(fail?'示例预览失败保留可恢复的原片':'示例只清理原片，保留同目录的另存副本',async t=>{
    const {join} = require('node:path')
    const f=fs.promises, root=await f.mkdtemp(join(require('node:os').tmpdir(),'snapkit-demo-test-'))
    t.after(()=>f.rm(root,{recursive:true,force:true}))
    let original, exported, message
    const quit=deferred()
    const electron={app:{on(){},whenReady:async()=>{},getPath:()=>root,quit:()=>quit.resolve()},
      dialog:{showMessageBox:async()=>({response:1}),showErrorBox:(_,text)=>{message=text}}}
    const kit={capabilities:()=>({recording:true}),init:async()=>{},
      async record({path}) {original=path;await f.writeFile(path,'recorded');return {path}},
      async previewRecording({path}) {
        if (fail) throw new Error('UNAVAILABLE')
        exported=join(require('node:path').dirname(path),'my-export.mp4')
        await f.copyFile(path,exported)
        return 'saved'
      },
    }
    const demo=require.resolve('../../examples/electron/demo.cjs')
    vm.runInNewContext(fs.readFileSync(demo,'utf8'),{AbortController,require:id=>{
      if (id==='electron') return electron
      if (id==='@chaitin/snapkit') return {snapkit:kit}
      return require(id)
    }})
    await quit.promise
    if(fail){assert.ok(message.includes(original));assert.equal(await f.readFile(original,'utf8'),'recorded')}
    else {assert.equal(await f.readFile(exported,'utf8'),'recorded');assert.equal(fs.existsSync(original),false)}
  })
}
