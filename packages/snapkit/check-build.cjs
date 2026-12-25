'use strict'
const fs = require('node:fs')
const path = require('node:path')
const { createHash } = require('node:crypto')
const pkg = require('./package.json')
const targets = ['darwin-universal', 'win32-x64', 'linux-x64', 'linux-arm64']
const root = path.resolve(__dirname, '../..')
const dir = path.resolve(process.env.SNAPKIT_NATIVE_DIR || path.join(__dirname, 'native'))
const file = target => 'snapkit-' + target + '.node'
const sha = data => createHash('sha256').update(data).digest('hex')

// 无 Git 基线或跨平台换行不同也能核对同一批源码。这里的摘要不是签名。
function fingerprint() {
  const hash = createHash('sha256')
  function add(rel) {
    const full = path.join(root, rel)
    if (fs.statSync(full).isDirectory()) {
      for (const name of fs.readdirSync(full).sort()) {
        if (!name.startsWith('.')) add(rel + '/' + name)
      }
    } else {
      const content = fs.readFileSync(full, 'utf8').replace(/\r\n/g, '\n')
      hash.update(rel + '\0' + content + '\0')
    }
  }
  for (const rel of ['.cargo/config.toml','Cargo.lock','Cargo.toml','build.rs','src','macos','crates/snapkit-napi/src',
    'crates/snapkit-napi/build.rs','crates/snapkit-napi/Cargo.toml','packages/snapkit/package.json',
    'packages/snapkit/index.cjs','packages/snapkit/index.mjs','packages/snapkit/index.d.ts',
    'packages/snapkit/preview','scripts/build-node.sh','scripts/cargo-macos.sh',
    'scripts/linux-glibc.Dockerfile']) add(rel)
  return hash.digest('hex')
}

function receipt(target, source) {
  const full = path.join(dir, file(target))
  return {target, source, version: pkg.version, api: 5, sha256: sha(fs.readFileSync(full))}
}

function record(target, source) {
  const host = process.platform === 'darwin' ? 'darwin-universal' : process.platform + '-' + process.arch
  if (target !== host || !targets.includes(target)) throw new Error('必须在目标平台验证原生模块')
  const full = path.join(dir, file(target))
  const addon = require(full)
  const methods = ['captureWithActions','init','cancel','pumpEvents','hasPins','beginRecording','recordingAvailable']
  if (addon.buildId?.() !== source || addon.version?.() !== pkg.version || addon.apiVersion?.() !== 5 ||
      methods.some(k => typeof addon.Engine?.prototype?.[k] !== 'function')) {
    throw new Error(target + ' 原生模块版本、构建来源或接口不符')
  }
  fs.writeFileSync(full + '.json', JSON.stringify(receipt(target, source)) + '\n')
}

function check(selected, source) {
  for (const target of selected) {
    if (!targets.includes(target)) throw new Error('未知平台：' + target)
    const full = path.join(dir, file(target))
    if (!fs.existsSync(full) || !fs.existsSync(full + '.json')) throw new Error('缺少模块或构建记录：' + target)
    const actual = JSON.parse(fs.readFileSync(full + '.json', 'utf8'))
    for (const [key, value] of Object.entries(receipt(target, source))) {
      if (actual[key] !== value) throw new Error(target + ' 构建记录不匹配：' + key)
    }
  }
}

function main([mode, target]) {
  const source = fingerprint()
  if (mode === '--fingerprint') return console.log(source)
  if (mode === '--record') return record(target, source)
  if (mode === '--stage') {
    const selected = target ? [target] : targets
    check(selected, source)
    const out = path.join(root, 'target', 'sdk')
    fs.mkdirSync(out, {recursive:true})
    const stage = fs.mkdtempSync(path.join(out, 'package-'))
    fs.mkdirSync(path.join(stage, 'native'))
    const manifest = {...pkg, snapkitBuild: {source, targets:selected}}
    delete manifest.scripts
    if (target) {
      const [os, arch] = target.split('-')
      manifest.os = [os]
      manifest.cpu = arch === 'universal' ? ['arm64','x64'] : [arch]
    }
    for (const name of ['index.cjs','index.d.ts','index.mjs','README.md']) {
      fs.copyFileSync(path.join(__dirname, name), path.join(stage, name))
    }
    fs.cpSync(path.join(__dirname,'preview'), path.join(stage,'preview'), {recursive:true})
    for (const name of selected.map(file)) fs.copyFileSync(path.join(dir, name), path.join(stage, 'native', name))
    fs.writeFileSync(path.join(stage, 'package.json'), JSON.stringify(manifest, null, 2) + '\n')
    return console.log(stage)
  }
  if (mode || dir !== path.join(__dirname, 'native')) throw new Error('指定输出目录时请使用 --stage')
  check(targets, source)
  if (fs.readdirSync(dir).some(n => n.endsWith('.node') && !targets.map(file).includes(n))) {
    throw new Error('原生模块目录中含有未声明的平台文件')
  }
  console.log('已校验平台：', targets.join(', '))
}
try { main(process.argv.slice(2)) } catch (err) { console.error(err.message); process.exitCode = 1 }
