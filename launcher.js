/** Browser workstation entry point; shares the compiled Electron backend.
 * Canonical launcher: ShorelineOps-Launcher.bat, ShorelineOps-Launcher.vbs,
 * and start.bat all run this file. It starts the localhost backend
 * (desktop/backend.cjs, port 4000), health-checks it, then opens the browser.
 * Dev note: for Vite development use `npm run dev:all` only (starts Vite plus
 * the server dev process that Vite proxies /api to). `npm run dev` alone has
 * no API server behind the proxy.
 */
const fs = require('node:fs')
const path = require('node:path')
const os = require('node:os')
const http = require('node:http')
const { spawn, spawnSync } = require('node:child_process')
const { launchBackend } = require('./desktop/backend.cjs')

const SILENT = process.argv.includes('--silent')
const LOG_FILE = path.join(__dirname, 'launcher.log')

function log(message) {
  const line = `[${new Date().toISOString()}] ${message}`
  if (!SILENT) console.log(line)
  try { fs.appendFileSync(LOG_FILE, line + os.EOL) } catch { /* log is best effort */ }
}

function openBrowser(url) {
  const command = process.platform === 'win32' ? 'rundll32.exe' : process.platform === 'darwin' ? 'open' : 'xdg-open'
  const args = process.platform === 'win32' ? ['url.dll,FileProtocolHandler', url] : [url]
  const child = spawn(command, args, { shell: false, windowsHide: true, stdio: 'ignore' })
  child.once('error', () => log('[Launcher] Browser could not open. Use the displayed local URL.'))
}

/** GET /api/setup/status; resolves {ok, body} and never rejects. */
function checkSetupStatus(origin) {
  return new Promise(resolve => {
    const request = http.get(`${origin}/api/setup/status`, response => {
      let body = ''
      response.on('data', chunk => { body += chunk; if (body.length > 8192) request.destroy() })
      response.on('end', () => resolve({ ok: response.statusCode === 200, body }))
    })
    request.setTimeout(1000, () => request.destroy())
    request.on('error', () => resolve({ ok: false, body: '' }))
  })
}

/** True when the response identifies as a ShorelineOps backend. */
function isShorelineOps(body) {
  try {
    const parsed = JSON.parse(body)
    return parsed !== null && typeof parsed === 'object' &&
      ('isInitialized' in parsed || 'initialized' in parsed || 'setupRequired' in parsed)
  } catch { return false }
}

/** Poll health until 200 or timeout. Returns true when healthy. */
async function waitForHealth(origin, timeoutMs = 30000) {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    const { ok } = await checkSetupStatus(origin)
    if (ok) return true
    await new Promise(resolve => setTimeout(resolve, 300))
  }
  return false
}

/** Kill the backend child tree. On Windows child.kill() can orphan
 * grandchildren, so use taskkill /T as the primary path there. */
function stopBackend(backend) {
  if (!backend || !backend.child || backend.child.killed) return
  const pid = backend.child.pid
  if (process.platform === 'win32' && pid) {
    const result = spawnSync('taskkill.exe', ['/PID', String(pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
    if (result.status === 0) return
  }
  try { backend.stop() } catch { /* already gone */ }
}

async function launchWorkstation({ env = process.env, root = __dirname, open = openBrowser } = {}) {
  const port = Number(env.PORT || 4000)
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('Invalid local port')
  const origin = `http://127.0.0.1:${port}`
  const url = `${origin}/app/login`

  // Port already serving ShorelineOps: reuse it, just open the browser.
  const existing = await checkSetupStatus(origin)
  if (existing.ok && isShorelineOps(existing.body)) {
    log(`[Launcher] ShorelineOps already running at ${origin}. Opening browser.`)
    open(url)
    return { origin, url, child: null, stop: () => {}, reused: true }
  }
  if (existing.ok) {
    throw new Error(`Port ${port} is in use by another application. Close it or set PORT to a free port, then retry. Log: ${LOG_FILE}`)
  }

  const userData = path.join(env.APPDATA || path.join(os.homedir(), '.local', 'share'), 'ShorelineOps', 'data')
  const backend = await launchBackend({ root, userData, env, port })

  const healthy = await waitForHealth(origin, 30000)
  if (!healthy) {
    stopBackend(backend)
    throw new Error(`Backend did not pass health check at ${origin}/api/setup/status within 30s. See log: ${LOG_FILE}`)
  }

  try { open(url) } catch (error) { stopBackend(backend); throw error }
  return { ...backend, url, stop: () => stopBackend(backend), reused: false }
}

if (require.main === module) {
  const { ensureWorkstationSecrets, ensureCompiledArtifacts } = require('./desktop/workstation-provision.cjs')
  const fail = message => {
    log(`[Launcher] ${message}`)
    log(`[Launcher] Log file: ${LOG_FILE}`)
    process.exitCode = 1
    if (SILENT && process.platform === 'win32') {
      // Surface the failure; silent mode must never fail invisibly.
      spawnSync('powershell.exe', ['-NoProfile', '-Command',
        `Add-Type -AssemblyName PresentationFramework; [System.Windows.MessageBox]::Show('ShorelineOps failed to start. See launcher.log in the ShorelineOps folder.','ShorelineOps Launcher')`],
        { windowsHide: true, stdio: 'ignore' })
    }
  }
  try {
    ensureCompiledArtifacts(__dirname)
  } catch (err) {
    fail(`Failed to compile build artifacts: ${err.message}`)
    process.exit(1)
  }
  const provisioned = ensureWorkstationSecrets(process.env)
  launchWorkstation({ env: provisioned.env }).then(backend => {
    log(`[Launcher] Workstation ready: ${backend.url}`)
    log(`[Launcher] Interactive Demo:  ${backend.origin}/demo/`)
    // Never print the bootstrap secret. Point at the key file only.
    log(`[Launcher] First-run setup key file: ${provisioned.keyNoticeFile}`)
    if (backend.reused) { process.exit(0) }
    log('[Launcher] Press Ctrl+C to stop.')
    let stopping = false
    const stop = () => {
      if (stopping) return
      stopping = true
      log('[Launcher] Stopping backend...')
      backend.stop()
      process.exit(0)
    }
    process.once('SIGINT', stop)
    process.once('SIGTERM', stop)
    process.once('exit', () => backend.stop())
    if (backend.child) backend.child.once('exit', () => { if (!stopping) process.exit(1) })
  }).catch(error => {
    fail(`Startup failed: ${error.message}. No browser was opened.`)
  })
}
module.exports = { launchWorkstation, waitForHealth, checkSetupStatus, isShorelineOps }
