'use strict'
// WebM 单视频轨。每个关键帧起一个 Cluster，末尾写 Cues 并回填 SeekHead。
// 时间以毫秒表示，不按固定帧率重建时间轴，尤其不能截掉最后一帧的静止段。
function number(value, width = 1) {
  while (value >= 256 ** width) width++
  const out = Buffer.alloc(width)
  out.writeUIntBE(value, 0, width)
  return out
}
function vint(length) {
  let width = 1
  while (length >= 2 ** (7 * width) - 1) width++
  return number(length + 2 ** (7 * width), width)
}
function tag(id, ...items) {
  const payload = items.map(v => typeof v === 'number' ? number(v) : typeof v === 'string' ? Buffer.from(v) : v)
  return Buffer.concat([number(id), vint(payload.reduce((sum,b)=>sum+b.length,0)), ...payload])
}
const CUES = 0x1c53bb6b
function seek(position) {
  return tag(0x114d9b74, tag(0x4dbb, tag(0x53ab,number(CUES)), tag(0x53ac,number(position,6))))
}

async function write(file, bytes, position) {
  for (let n=0; n<bytes.length;) {
    const {bytesWritten} = await file.write(bytes,n,bytes.length-n,position+n)
    if (!bytesWritten) throw new Error('OUTPUT_FAILED')
    n += bytesWritten
  }
}

async function webm(file, video, codec, frames) {
  if (!['vp8','vp9'].includes(codec)) throw new Error('INVALID_ARGUMENT')
  const ebml = tag(0x1a45dfa3,tag(0x4286,1),tag(0x42f7,1),tag(0x42f2,4),tag(0x42f3,8),
    tag(0x4282,'webm'),tag(0x4287,4),tag(0x4285,2))
  const duration = Buffer.alloc(8)
  duration.writeDoubleBE(video.durationMs)
  const info = tag(0x1549a966,tag(0x2ad7b1,1000000),tag(0x4d80,'SnapKit'),tag(0x5741,'SnapKit'),tag(0x4489,duration))
  const track = tag(0x1654ae6b,tag(0xae,tag(0xd7,1),tag(0x73c5,1),tag(0x83,1),tag(0x9c,0),
    tag(0x86,codec === 'vp8' ? 'V_VP8' : 'V_VP9'),tag(0xe0,tag(0xb0,video.width),tag(0xba,video.height))))
  const header = Buffer.concat([ebml, number(0x18538067), Buffer.alloc(8)])
  const base = header.length
  let offset = 0, start = 0, index = 0, bytes = 0
  const cues = [], blocks = []
  async function append(data) {
    await write(file,data,base+offset)
    offset += data.length
  }
  await write(file,header,0)
  await append(Buffer.concat([seek(0),info,track]))
  async function flush() {
    if (!blocks.length) return
    await append(tag(0x1f43b675,tag(0xe7,start),...blocks))
    blocks.length = 0
    bytes = 0
  }
  return {
    async push(packet) {
      const frame = frames[index]
      const {data,key,timestamp} = packet
      if (!frame || timestamp !== frame.time*1000 || !(data instanceof Uint8Array) || !data.length ||
          data.length>16*1024*1024 || (!index && !key)) throw new Error('OUTPUT_FAILED')
      if (key || frame.time-start>32767 || bytes>4*1024*1024) await flush()
      if (!blocks.length) start = frame.time
      if (key) cues.push(tag(0xbb,tag(0xb3,start),tag(0xb7,tag(0xf7,1),tag(0xf1,offset))))
      const block = Buffer.concat([Buffer.from([0x81]),number(frame.time-start,2),Buffer.from([0]),data])
      const ref = key ? [] : [tag(0xfb, signed(frames[index-1].time-frame.time))]
      blocks.push(tag(0xa0,tag(0xa1,block),tag(0x9b,frame.duration),...ref))
      bytes += block.length
      index++
    },
    async finish() {
      if (index !== frames.length) throw new Error('OUTPUT_FAILED')
      await flush()
      const cueOffset = offset
      await append(tag(CUES,...cues))
      await write(file,seek(cueOffset),base)
      const length = Buffer.alloc(8)
      length.writeBigUInt64BE((1n<<56n) | BigInt(offset))
      await write(file,length,base-8)
    },
  }
}
function signed(value) {
  const ref = Buffer.alloc(6)
  ref.writeIntBE(value,0,6)
  return ref
}
module.exports = { webm, write }
