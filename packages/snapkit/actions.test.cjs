'use strict'
const { test } = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const vm = require('node:vm')

// 只模拟原生完成消息，不启动桌面会话或访问真实剪贴板。
function client(captureWithActions, runtime = {}) {
  const module = {}
  const addon = { version: () => require('./package.json').version, apiVersion: () => runtime.apiVersion ?? 4, Engine: class {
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
