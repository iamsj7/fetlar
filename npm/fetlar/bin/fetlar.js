#!/usr/bin/env node
// Runs the Fetlar program for this computer. npm installs only the matching @fetlar/<platform>-<arch>
// package (see optionalDependencies), which holds the real binary; this file starts it with the same
// arguments, standard input and output (so `npx -y fetlar mcp` works as an MCP server), and exit code.
'use strict'
const { spawn } = require('node:child_process')
const fs = require('node:fs')
const path = require('node:path')

const supported = ['darwin-arm64', 'darwin-x64', 'linux-arm64', 'linux-x64', 'win32-arm64', 'win32-x64']
const key = `${process.platform}-${process.arch}`
if (!supported.includes(key)) {
  console.error(`fetlar: no build for ${key}. Builds exist for ${supported.join(', ')}. See https://fetlar.dev/download/`)
  process.exit(1)
}

const exe = process.platform === 'win32' ? 'fetlar.exe' : 'fetlar'
let bin
try {
  bin = path.join(path.dirname(require.resolve(`@fetlar/${key}/package.json`)), 'bin', exe)
} catch {
  console.error(
    `fetlar: the package @fetlar/${key} is missing. npm skips it when optional dependencies are turned off ` +
      '(--omit=optional or --no-optional). Install again without that option, or see https://fetlar.dev/download/',
  )
  process.exit(1)
}
if (process.platform !== 'win32') {
  try {
    fs.accessSync(bin, fs.constants.X_OK)
  } catch {
    try {
      fs.chmodSync(bin, 0o755)
    } catch {}
  }
}

const child = spawn(bin, process.argv.slice(2), { stdio: 'inherit', windowsHide: true })
for (const sig of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
  process.on(sig, () => {
    if (!child.killed) child.kill(sig)
  })
}
child.on('error', (e) => {
  console.error(`fetlar: could not start ${bin}: ${e.message}`)
  process.exit(1)
})
child.on('exit', (code, signal) => {
  if (signal) process.kill(process.pid, signal)
  else process.exit(code ?? 1)
})
