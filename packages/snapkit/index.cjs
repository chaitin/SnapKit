'use strict'
const { join, isAbsolute } = require('node:path')
const { version, snapkitBuild } = require('./package.json')
const codes = new Set(['CANCELLED','INVALID_ARGUMENT','BUSY','PERMISSION_DENIED','UNAVAILABLE','CAPTURE_FAILED','OUTPUT_FAILED'])
class SnapKitError extends Error {
  constructor(code, cause) { super(code, { cause }); this.name = 'SnapKitError'; this.code = code }
}
function asError(error) {
  if (error instanceof SnapKitError) return error
  return new SnapKitError(codes.has(error.message) ? error.message : 'UNAVAILABLE', error)
}
function load() {
  if (process.type === 'renderer') throw new SnapKitError('UNAVAILABLE')
  const platform = process.platform === 'darwin' ? 'darwin-universal' : process.platform + '-' + process.arch
  const addon = require(join(__dirname, 'native', 'snapkit-' + platform + '.node'))
  if (addon.version?.() !== version || addon.apiVersion?.() !== 5 ||
      (snapkitBuild && addon.buildId?.() !== snapkitBuild.source) ||
      !['init','captureWithActions','cancel','pumpEvents','hasPins','beginRecording','recordingAvailable'].every(k => typeof addon.Engine?.prototype?.[k] === 'function')) {
    throw new SnapKitError('INCOMPATIBLE')
  }
  return new addon.Engine()
}
// 普通 Node 没有 AppKit 主循环，多个实例共用一个泵，最后一张钉图关闭后释放。
let pinTimer
function keepPinsResponsive(engine) {
  if (pinTimer || !engine.hasPins?.()) return
  pinTimer = setInterval(() => {
    engine.pumpEvents()
    if (!engine.hasPins()) {
      clearInterval(pinTimer)
      pinTimer = undefined
    }
  }, 16)
}
function createSnapKit() {
  let engine, warming, active = false
  function native() { return engine ??= load() }
  async function begin(options, controlled) {
    if (!options || typeof options !== 'object' || Array.isArray(options) ||
        Object.keys(options).some(k => !['path','mode','cursor','countdownSec','maxDurationMs','signal','locale'].includes(k))) {
      throw new SnapKitError('INVALID_ARGUMENT')
    }
    const {path, mode = 'region', cursor = true, countdownSec = 3, maxDurationMs, locale = 'zh-CN', signal} = options
    if (typeof path !== 'string' || !isAbsolute(path) || path.includes('\0') || !/\.mp4$/i.test(path) ||
        !['region','display'].includes(mode) || typeof cursor !== 'boolean' || ![0,3,5].includes(countdownSec) ||
        !['zh-CN','en-US'].includes(locale) || (signal !== undefined && !(signal instanceof AbortSignal)) ||
        (maxDurationMs !== undefined && (!Number.isSafeInteger(maxDurationMs) || maxDurationMs < 1000))) {
      throw new SnapKitError('INVALID_ARGUMENT')
    }
    if (signal?.aborted) return null
    if (active) throw new SnapKitError('BUSY')
    active = true
    let request, timer, readyTimer
    const abort = () => request.cancel()
    const cleanup = () => {
      clearInterval(timer)
      clearInterval(readyTimer)
      signal?.removeEventListener('abort', abort)
      active = false
    }
    try {
      const instance = native()
      request = instance.beginRecording({path, mode, cursor, countdownSec, maxDurationMs, locale})
      if (process.platform === 'darwin' && !process.versions.electron) {
        timer = setInterval(() => { if (!pinTimer) instance.pumpEvents() }, 10)
      }
      signal?.addEventListener('abort', abort, {once:true})
      const finished = request.finish().catch(error => {
        const e = asError(error)
        if (e.code === 'CANCELLED') return null
        throw e
      }).finally(cleanup)
      if (!controlled) return finished
      const session = Object.freeze({
        finished,
        stop() { request.stop(); return finished },
        cancel() { request.cancel(); return finished },
      })
      // 首帧与最终结果可能落在同一轮事件循环，不能漏掉快速完成的录像。
      return new Promise((resolve, reject) => {
        finished.then(
          () => resolve(request.started() ? session : null),
          error => request.started() ? resolve(session) : reject(error),
        )
        readyTimer = setInterval(() => {
          if (request.started()) { clearInterval(readyTimer); resolve(session) }
        }, 16)
      })
    } catch (err) {
      request?.cancel()
      cleanup()
      throw asError(err)
    }
  }
  return Object.freeze({
    capabilities() {
      try { return {recording: native().recordingAvailable()} } catch (err) { throw asError(err) }
    },
    record(options) { return begin(options, false) },
    startRecording(options) { return begin(options, true) },
    async previewRecording(video, options) {
      if (process.type !== 'browser' || !process.versions.electron) throw new SnapKitError('UNAVAILABLE')
      if (active) throw new SnapKitError('BUSY')
      active = true
      try {
        return await require('./preview/main.cjs').preview(video, options)
      } catch (error) {
        throw asError(error)
      } finally {
        active = false
      }
    },
    async init() {
      if (warming) return warming
      warming = (async () => {
        let timer
        try {
          const instance = native()
          const ready = instance.init()
          if (process.platform === 'darwin' && !process.versions.electron) {
            timer = setInterval(() => { if (!pinTimer) instance.pumpEvents() }, 10)
          }
          await ready
        } catch (error) { throw asError(error) }
        finally { clearInterval(timer) }
      })()
      try { await warming } finally { warming = undefined }
    },
    async capture(options = {}) {
      if (!options || typeof options !== 'object' || Array.isArray(options) ||
          Object.keys(options).some(k => !['output', 'path', 'signal', 'actions','features','tooltips','locale','magnifier'].includes(k))) throw new SnapKitError('INVALID_ARGUMENT')
      const { output = 'png', path, signal, actions = {}, features = {}, tooltips = false, locale = 'zh-CN', magnifier = true } = options
      if (typeof magnifier !== 'boolean') throw new SnapKitError('INVALID_ARGUMENT')
      if (!features || typeof features !== 'object' || Array.isArray(features)) throw new SnapKitError('INVALID_ARGUMENT')
      const disabledFeatures = []
      for (const [name, enabled] of Object.entries(features)) {
        if (!['scroll','pin','saveAs'].includes(name) || typeof enabled !== 'boolean') throw new SnapKitError('INVALID_ARGUMENT')
        if (!enabled) disabledFeatures.push(name)
      }
      if (typeof tooltips !== 'boolean' || !['zh-CN','en-US'].includes(locale)) throw new SnapKitError('INVALID_ARGUMENT')
      if (!actions || typeof actions !== 'object' || Array.isArray(actions)) throw new SnapKitError('INVALID_ARGUMENT')
      const handlers = new Map(Object.entries(actions))
      for (const [name, handler] of handlers) {
        if (!['ocr', 'translate', 'share'].includes(name) || typeof handler !== 'function') throw new SnapKitError('INVALID_ARGUMENT')
      }
      if (!['png', 'clipboard', 'file'].includes(output) ||
          (output === 'file' ? (typeof path !== 'string' || !isAbsolute(path) || path.includes('\0')) : path !== undefined) ||
          (signal !== undefined && !(signal instanceof AbortSignal))) throw new SnapKitError('INVALID_ARGUMENT')
      if (signal?.aborted) return null
      if (active) throw new SnapKitError('BUSY')
      active = true
      let timer, reply
      const abort = () => engine?.cancel()
      try {
        const instance = native()
        const request = instance.captureWithActions(output, path, [...handlers.keys()], tooltips, locale, disabledFeatures, magnifier)
        // 普通 Node 没有 Cocoa 主循环；Electron 的主循环始终由 Electron 自己管理。
        if (process.platform === 'darwin' && !process.versions.electron) timer = setInterval(() => {
          if (!pinTimer) engine.pumpEvents()
        }, 10)
        signal?.addEventListener('abort', abort, {once:true})
        reply = await request
      } catch (error) {
        const e = asError(error)
        if (e.code === 'CANCELLED') return null
        throw e
      } finally {
        clearInterval(timer)
        signal?.removeEventListener('abort', abort)
        active = false
      }
      if (reply.action === 'handled') {
        if (process.platform === 'darwin' && !process.versions.electron) keepPinsResponsive(engine)
        return null
      }
      if (reply.action) {
        const handler = handlers.get(reply.action)
        if (!handler || !Buffer.isBuffer(reply.data)) throw new SnapKitError('INCOMPATIBLE')
        await handler(reply.data)
        return null
      }
      if (output === 'png' && !Buffer.isBuffer(reply.data)) throw new SnapKitError('INCOMPATIBLE')
      return output === 'png' ? reply.data : true
    },
    cancel() { return engine?.cancel() ?? false },
    hasPins() { return engine?.hasPins?.() ?? false },
  })
}
module.exports = { snapkit: createSnapKit(), createSnapKit, SnapKitError, version }
