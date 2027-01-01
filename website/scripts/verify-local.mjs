#!/usr/bin/env node
// 起一个 preview（只绑 localhost）→ 跑 screenshot.mjs 的全部断言 → 无论如何都收掉服务。
// 用法：npm run verify（可选参数是截图目录）；端口来自 scripts/serve-local.mjs（默认 4175），
// 与同机别的项目互不干扰。任一断言失败以非 0 退出。
import { spawn } from 'node:child_process'
import { BASE, PORT } from './serve-local.mjs'

/** 探测一次 preview 是否已经能返回 200。 */
async function serving() {
  try {
    const res = await fetch(BASE)
    return res.status === 200
  } catch {
    return false
  }
}

async function waitForServer(tries = 60) {
  for (let i = 0; i < tries; i += 1) {
    if (await serving()) return true
    await new Promise((r) => setTimeout(r, 500))
  }
  return false
}

const server = spawn(
  'npx',
  ['vite', 'preview', '--host', 'localhost', '--port', String(PORT), '--strictPort'],
  { stdio: ['ignore', 'ignore', 'inherit'], detached: true },
)
server.unref()

// preview 是独立进程组，按组杀掉，避免 vite 的子进程残留占用端口。
function stopServer() {
  try {
    process.kill(-server.pid, 'SIGTERM')
  } catch {
    // 已经退出，无事可做
  }
}

let code = 1
try {
  if (!(await waitForServer())) throw new Error(`preview 没能在 localhost:${PORT} 起来`)
  const child = spawn(process.execPath, ['scripts/screenshot.mjs', ...process.argv.slice(2)], {
    stdio: 'inherit',
    env: { ...process.env, PREVIEW_URL: BASE },
  })
  code = await new Promise((resolve) => child.on('exit', (c) => resolve(c ?? 1)))
} catch (err) {
  console.error(err.message)
} finally {
  stopServer()
}
process.exit(code)
