'use strict'
// 运行在 Electron 隔离世界。页面只可选择预设，不接触文件路径、IPC 通道或写入数据。
const {contextBridge, ipcRenderer} = require('electron')
const invoke = (op,arg) => ipcRenderer.invoke('snapkit:preview',op,arg)
const info = invoke('info')
let busy = false, cancelled = false
function config(codec, {width,height}) {
  return {codec:codec==='vp8'?'vp8':'vp09.00.40.08',width,height,framerate:30,
    bitrate:Math.max(400000,Math.min(6000000,width*height*3)),
    hardwareAcceleration:'prefer-software', latencyMode:'quality'}
}
async function encode(codec, initial, progress) {
  const settings = config(codec,await info)
  let failure, wake, input = 0, output = 0, queue = []
  const error = e => { failure = e; wake?.() }
  const encoder = new VideoEncoder({error,output(chunk) {
    const data = new Uint8Array(chunk.byteLength)
    chunk.copyTo(data)
    queue.push({key:chunk.type==='key',timestamp:chunk.timestamp,data})
    output++
  }})
  const decoder = new VideoDecoder({error,output(frame) {
    try {
      if (!cancelled && !failure) encoder.encode(frame, {keyFrame:input++ % 90 === 0})
    } catch (e) { error(e) } finally { frame.close() }
  }})
  try {
    encoder.configure(settings)
    decoder.configure({...initial.decoder, hardwareAcceleration:'prefer-software', optimizeForLatency:true})
    // 解码器保持连续参考帧；分批回传已压缩数据，避免缓存整段视频或依赖实时播放速度。
    while (!cancelled) {
      if (failure) throw failure
      // IPC 等待期间编码器仍会回调，先切换队列，不能清掉此时收到的帧。
      const sent = queue
      queue = []
      const next = await invoke('next',sent)
      if (cancelled) break
      if (failure) throw failure
      if (next.status !== 'frames') throw new Error('OUTPUT_FAILED')
      if (!next.packets.length) break
      for (const packet of next.packets) decoder.decode(new EncodedVideoChunk(packet))
      while (!failure && decoder.decodeQueueSize > 12) {
        await new Promise(resolve=>{ wake = resolve; decoder.ondequeue = resolve })
        decoder.ondequeue = wake = null
      }
      if (encoder.encodeQueueSize > 12) await encoder.flush()
      progress(Math.min(99,Math.floor(100*output/initial.count)))
    }
    if (!cancelled) {
      await decoder.flush()
      await encoder.flush()
      if (!cancelled && (failure || output !== initial.count)) throw new Error('OUTPUT_FAILED')
    }
    return cancelled ? invoke('cancel-export') : invoke('done',queue)
  } finally {
    if (decoder.state!=='closed') decoder.close()
    if (encoder.state!=='closed') encoder.close()
  }
}
contextBridge.exposeInMainWorld('recording',{
  async info() {
    const {decoder,...meta} = await info
    const codecs = []
    if (typeof VideoEncoder==='function' && typeof VideoDecoder==='function' &&
        (await VideoDecoder.isConfigSupported({...decoder,hardwareAcceleration:'prefer-software'}).catch(()=>null))?.supported) {
      for (const id of ['vp9','vp8']) {
        try {
          if ((await VideoEncoder.isConfigSupported(config(id,meta))).supported) codecs.push(id)
        } catch {}
      }
    }
    return {...meta,codecs}
  },
  async save(codec,progress) {
    if (busy || !['h264','vp8','vp9'].includes(codec)) return 'error'
    busy = true
    cancelled = false
    try {
      let result = await invoke('save',codec)
      if (result.status==='encode') result = await encode(codec,result,progress)
      return result.status
    } catch {
      await invoke('cancel-export').catch(()=>{})
      return 'error'
    } finally { busy = false }
  },
  cancelExport() {
    if (!busy || cancelled) return
    cancelled = true
    invoke('interrupt').catch(()=>{})
  },
  action() { if (!busy) invoke('action').catch(()=>{}) },
  close() { invoke('close').catch(()=>{}) },
})
