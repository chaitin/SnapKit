import { createHash } from 'node:crypto'
import { open, realpath } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'

// 由宿主签名版本内的发布清单提供预期摘要，不从截图工具的安装目录读取清单。
async function checkedHash(path, expected) {
  if (!/^[a-f0-9]{64}$/.test(expected) || (await realpath(path)) !== resolve(path)) return false
  const file = await open(path, 'r')
  try {
    const stat = await file.stat()
    if (!stat.isFile() || stat.size > 128 * 1024 * 1024) return false
    const hash = createHash('sha256')
    for await (const chunk of file.createReadStream({ autoClose: false })) hash.update(chunk)
    return hash.digest('hex') === expected
  } finally {
    await file.close()
  }
}

export async function verifyInstall(cli, release) {
  if (!release) return false
  const agent = join(dirname(cli), process.platform === 'darwin' ? 'SnapKitAgent' :
    process.platform === 'win32' ? 'snapkit-agent.exe' : 'snapkit-agent')
  const checks = [checkedHash(cli, release.cli), checkedHash(agent, release.agent)]
  if (process.platform === 'darwin') checks.push(checkedHash(join(dirname(cli), '..', 'Info.plist'), release.plist))
  return (await Promise.all(checks)).every(Boolean)
}
