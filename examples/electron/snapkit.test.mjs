import { test } from 'node:test'
import assert from 'node:assert/strict'
import { createSnapKit } from './snapkit.mjs'
import { createHash } from 'node:crypto'
import { mkdtemp, writeFile, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { verifyInstall } from './verify-install.mjs'

test('身份校验覆盖客户端、服务及替换后的文件', {skip:process.platform !== 'linux'}, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'snapkit-check-'))
  try {
    const cli = join(dir, 'snapkit'), agent = join(dir, 'snapkit-agent')
    await writeFile(cli, 'cli')
    await writeFile(agent, 'agent')
    const sha = text => createHash('sha256').update(text).digest('hex')
    const pins = {cli:sha('cli'), agent:sha('agent')}
    assert.equal(await verifyInstall(cli, pins), true)
    await writeFile(agent, 'different')
    assert.equal(await verifyInstall(cli, pins), false)
  } finally {
    await rm(dir, { recursive: true })
  }
})

const mock = (options = {}) => createSnapKit({ cli: process.execPath, enabled: true, verify: async () => false, ...options })
test('拒绝相对路径', () => assert.throws(() => mock({cli:'snapkit'})))
test('预检时宿主关闭，不启动版本查询或旧截图', async () => {
  let resume
  const pending = new Promise(resolve => { resume = resolve })
  const app = mock({verify: () => pending, legacyCapture: () => assert.fail()})
  const a = app.capture()
  app.close()
  resume(true)
  await a
})
test('不执行未通过发布身份验证的文件，不把验证异常当成授权', async () => {
  const app = mock({verify: async () => {throw new Error('验签错误')}, legacyCapture: () => assert.fail()})
  await assert.rejects(app.capture(), /无法确认/)
})
test('仅在请求前允许旧版复制，不把剪贴板当 PNG 返回', async () => {
  let calls = 0
  const app = mock({legacyCapture: async () => { calls++ }})
  await app.capture()
  await assert.rejects(app.capturePng())
  assert.equal(calls, 1)
})
test('宿主关闭会撤销正在预检的调用，忙碌时不抢占', async () => {
  let resume
  const pending = new Promise(resolve => { resume = resolve })
  const app = mock({verify: () => pending, legacyCapture: () => assert.fail()})
  const a = app.capture()
  await assert.rejects(app.capture(), /已有截图/)
  app.close()
  resume(false)
  await a
})
