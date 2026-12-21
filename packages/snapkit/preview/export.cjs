'use strict'
const { randomUUID } = require('node:crypto')
const { open, link, lstat, unlink } = require('node:fs/promises')
const { dirname, extname, join, isAbsolute } = require('node:path')
const { read } = require('./source.cjs')
const { webm, write } = require('./webm.cjs')

// 仅主进程保存系统对话框返回的路径。编码器永远不能指定目标或写入任意容器。
function extension(codec) {
  if (codec === 'h264') return 'mp4'
  if (codec === 'vp8' || codec === 'vp9') return 'webm'
  throw new Error('INVALID_ARGUMENT')
}
async function createExport(source, video, selected, codec, signal) {
  const {sizeBytes} = video
  const ext = '.' + extension(codec)
  const target = extname(selected) ? selected : selected + ext
  if (!isAbsolute(target) || extname(target).toLowerCase() !== ext) throw new Error('EXTENSION')
  try {
    await lstat(target)
    throw new Error('EXISTS')
  } catch (err) {
    if (err.code !== 'ENOENT') throw err
  }
  signal.throwIfAborted()
  const temp = join(dirname(target), '.snapkit-' + randomUUID() + '.part')
  const file = await open(temp, 'wx', 0o600)
  let next = 0, closed = false, mux
  async function discard() {
    if (closed) return
    closed = true
    try { await file.close() } finally { await unlink(temp) }
  }
  try {
    if (codec !== 'h264') mux = await webm(file,video,codec,source.frames)
    return {
      discard,
      async advance(packets, done) {
        signal.throwIfAborted()
        if (closed || !mux || !Array.isArray(packets) || packets.length > 256) throw new Error('INVALID_ARGUMENT')
        for (const packet of packets) await mux.push(packet)
        if (done) return null
        const batch = await source.batch(next)
        next += batch.length
        return batch
      },
      async publish() {
        if (mux) {
          if (next !== source.frames.length) throw new Error('OUTPUT_FAILED')
          await mux.finish()
        } else {
          // 原片直接拷贝，不二次压缩；从已核验的同一个文件句柄读，避免重新打开路径。
          for (let at=0; at<sizeBytes; at+=1024*1024) {
            signal.throwIfAborted()
            await write(file, await read(source.file,at,Math.min(1024*1024,sizeBytes-at)), at)
          }
          if ((await file.stat()).size !== sizeBytes || (await source.file.stat()).size !== sizeBytes) {
            throw new Error('OUTPUT_FAILED')
          }
        }
        await file.sync()
        await file.close()
        signal.throwIfAborted()
        // 与录制输出相同：只在完整成片后提交，不覆盖用户或并发创建的同名文件。
        await link(temp,target)
      },
    }
  } catch (err) {
    await discard()
    throw err
  }
}
module.exports = { createExport, extension }
