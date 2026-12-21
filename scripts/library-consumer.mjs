// 在已从本地 tgz 安装依赖的独立项目中运行，由 test-library-x11.sh 驱动隔离桌面。
import assert from 'node:assert/strict'
import {createRequire} from 'node:module'
import {readFileSync, existsSync} from 'node:fs'
import {resolve} from 'node:path'
import {snapkit,createSnapKit,SnapKitError,version} from '@chaitin/snapkit'
const require = createRequire(import.meta.url)
assert.equal(require('@chaitin/snapkit').snapkit, snapkit)
assert.equal(version,'0.5.0')
const error = code => e => e instanceof SnapKitError && e.code === code
await assert.rejects(snapkit.capture({output:'file',path:'relative'}),error('INVALID_ARGUMENT'))
await assert.rejects(snapkit.capture({output:'png',silent:true}),error('INVALID_ARGUMENT'))
await snapkit.init()
await snapkit.init()
assert.equal(snapkit.cancel(), false)
const abort = new AbortController()
const early = snapkit.capture({signal:abort.signal})
abort.abort()
assert.equal(await early,null)
const other=createSnapKit()
const pngPromise=snapkit.capture()
assert.equal(other.cancel(),false)
await assert.rejects(other.capture(),error('BUSY'))
await assert.rejects(snapkit.capture(),error('BUSY'))
console.log('就绪',process.pid,'png')
const png=await pngPromise
assert(Buffer.isBuffer(png));assert.equal(png.subarray(0,8).toString('hex'),'89504e470d0a1a0a')
assert.equal(png.readUInt32BE(16),250);assert.equal(png.readUInt32BE(20),140)
const path=resolve('image.png')
const file=async()=>snapkit.capture({output:'file',path})
console.log('就绪',process.pid,'esc')
assert.equal(await file(),null);assert(!existsSync(path))
console.log('就绪',process.pid,'file')
assert.equal(await file(),true)
const bytes=readFileSync(path);assert.equal(bytes.readUInt32BE(16),250);assert.notDeepEqual(bytes,png)
console.log('就绪',process.pid,'duplicate')
await assert.rejects(file(),error('OUTPUT_FAILED'));assert.deepEqual(readFileSync(path),bytes)
console.log('就绪',process.pid,'copy')
assert.equal(await other.capture({output:'clipboard'}),true)
console.log('已复制')
await new Promise(resolve => process.stdin.once('data',resolve))
process.stdin.pause()
console.log('完成')
