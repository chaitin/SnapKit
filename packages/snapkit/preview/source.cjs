'use strict'
// 只读 SnapKit Movie 产出的单轨、无 B 帧、毫秒时间基的 AVC 文件。不作为任意 MP4 解析器。
const { open, lstat } = require('node:fs/promises')
const { isAbsolute } = require('node:path')

function check(ok) {
  if (!ok) throw new Error('INVALID_ARGUMENT')
}

async function read(file, offset, length) {
  const bytes = Buffer.alloc(length)
  for (let n = 0; n < length;) {
    const { bytesRead } = await file.read(bytes, n, length - n, offset + n)
    check(bytesRead > 0)
    n += bytesRead
  }
  return bytes
}

// 跳过 mdat，只读样本表。整个转码过程中按批次读原始压缩帧，保留静止画面的时长。
async function movieIndex(file, size) {
  for (let at = 0; at + 8 <= size;) {
    const header = await read(file, at, Math.min(16, size - at))
    const small = header.readUInt32BE(0)
    const length = small === 1 ? Number(header.readBigUInt64BE(8)) : small
    check(length >= (small === 1 ? 16 : 8) && at + length <= size)
    if (header.toString('ascii', 4, 8) === 'moov') {
      check(small !== 1 && length <= 32 * 1024 * 1024)
      return read(file, at + 8, length - 8)
    }
    at += length
  }
  throw new Error('INVALID_ARGUMENT')
}

function child(parent, name, skip = 0) {
  for (let at = skip; at + 8 <= parent.length;) {
    const size = parent.readUInt32BE(at)
    check(size >= 8 && at + size <= parent.length)
    if (parent.toString('ascii', at + 4, at + 8) === name) return parent.subarray(at + 8, at + size)
    at += size
  }
}

function samples(moov, video) {
  const mdia = child(child(moov, 'trak'), 'mdia')
  const mdhd = child(mdia, 'mdhd')
  check(mdhd.readUInt32BE(mdhd[0] === 1 ? 20 : 12) === 1000)
  const table = child(child(mdia, 'minf'), 'stbl')
  const avc = child(child(table, 'stsd'), 'avc1', 8)
  check(avc.readUInt16BE(24) === video.width && avc.readUInt16BE(26) === video.height)
  const description = child(avc, 'avcC', 78)
  check(description?.length >= 7 && description[0] === 1 && !child(table, 'ctts'))
  const codec = 'avc1.' + description.toString('hex', 1, 4)
  const sizes = child(table, 'stsz'), times = child(table, 'stts'), keys = child(table, 'stss')
  const fixed = sizes.readUInt32BE(4), count = sizes.readUInt32BE(8)
  check(count > 0 && count <= 2_000_000 && (fixed || sizes.length === 12 + count * 4))
  const chunks = child(table, 'stco')
  // 单轨 writer 无交错，所有样本紧邻。支持 32/64 位块偏移及固定样本大小。
  const first = chunks ? chunks.readUInt32BE(8) : Number(child(table, 'co64').readBigUInt64BE(8))
  let offset = first, time = 0, remaining = 0, run = 8, duration = 0, key = 8
  const frames = []
  for (let i = 0; i < count; i++) {
    if (!remaining) {
      remaining = times.readUInt32BE(run)
      duration = times.readUInt32BE(run + 4)
      check(remaining && duration && remaining <= count - i)
      run += 8
    }
    const length = fixed || sizes.readUInt32BE(12 + i * 4)
    check(length && length <= 16 * 1024 * 1024 && offset + length <= video.sizeBytes)
    const sync = !keys || (key < keys.length && keys.readUInt32BE(key) === i + 1)
    if (sync) key += 4
    frames.push({ offset, length, time, duration, sync })
    offset += length
    time += duration
    remaining--
  }
  check(frames[0].sync && time === video.durationMs)
  return { frames, decoder: { codec, description: Uint8Array.from(description) } }
}

async function openRecording(video) {
  check(video && typeof video.path === 'string' && isAbsolute(video.path) && /\.mp4$/i.test(video.path))
  for (const n of [video.width, video.height, video.durationMs, video.sizeBytes]) check(Number.isSafeInteger(n) && n > 0)
  check(Math.max(video.width,video.height) <= 1920 && Math.min(video.width,video.height) <= 1080)
  const before = await lstat(video.path)
  check(before.isFile() && before.size === video.sizeBytes)
  const file = await open(video.path, 'r')
  try {
    const info = await file.stat()
    check(info.isFile() && info.size === before.size && info.ino === before.ino && info.dev === before.dev)
    const { frames, decoder } = samples(await movieIndex(file, info.size), video)
    return {
      file, frames, decoder,
      async batch(start) {
        const packets = []
        let bytes = 0
        for (let i=start; i<frames.length && packets.length<12 && bytes<1024*1024; i++) {
          const f = frames[i]
          const data = await read(file, f.offset, f.length)
          packets.push({ type:f.sync ? 'key' : 'delta', timestamp:f.time*1000, duration:f.duration*1000, data })
          bytes += f.length
        }
        return packets
      },
    }
  } catch (e) {
    await file.close()
    throw e
  }
}

// 预览窗口独享的媒体资源。按需处理拖动/回放，不暴露真实路径或读取别的文件。
function movieResponse(file, size, range) {
  let start = 0, end = size - 1
  if (range) {
    const m = /^bytes=(\d+)-(\d*)$/.exec(range)
    start = m ? Number(m[1]) : size
    if (m?.[2]) end = Math.min(end, Number(m[2]))
    if (start > end) return new Response(null, {status:416, headers:{'Content-Range':'bytes */'+size}})
  }
  const headers = { 'Content-Type':'video/mp4', 'Cache-Control':'no-store', 'Accept-Ranges':'bytes', 'Content-Length':String(end-start+1) }
  if (range) headers['Content-Range'] = 'bytes ' + start + '-' + end + '/' + size
  const stream = new ReadableStream({
    async pull(controller) {
      const data = await read(file, start, Math.min(256*1024, end-start+1))
      start += data.length
      controller.enqueue(data)
      if (start > end) controller.close()
    },
  })
  return new Response(stream, {status:range ? 206 : 200, headers})
}
module.exports = { openRecording, movieResponse, read }
