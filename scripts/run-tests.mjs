import { mkdtempSync, readdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { spawnSync } from 'node:child_process'
import { randomBytes } from 'node:crypto'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const directory = mkdtempSync(path.join(tmpdir(), 'shoreline-regression-'))
const dist = path.join(root, 'server', 'dist')
// Do not inherit database credentials or load a developer's .env in tests.
const env = {
  PATH: process.env.PATH, SystemRoot: process.env.SystemRoot,
  TEMP: process.env.TEMP, TMP: process.env.TMP, NODE_ENV: 'test',
  DATABASE_URL: '', SQLITE_PATH: path.join(directory, 'system.sqlite'),
  JWT_SECRET: randomBytes(32).toString('hex'), SHORELINE_FACILITY_ID: 'default',
}
if (process.platform === 'win32') {
  // Native PowerShell/CMD/Git Bash need these OS paths and command-discovery settings.
  // Keep an explicit allowlist: no inherited DB, provider, token or application configuration.
  for (const name of ['SystemDrive', 'WINDIR', 'OS', 'USERPROFILE', 'APPDATA', 'LOCALAPPDATA', 'COMSPEC', 'PATHEXT', 'HOME', 'HOMEDRIVE', 'HOMEPATH', 'PSModulePath']) {
    if (process.env[name] !== undefined) env[name] = process.env[name]
  }
}
function run(args, cwd, childEnv = env, timeout = 600_000) {
  const result = spawnSync(process.execPath, args, { cwd, env: childEnv, stdio: 'inherit', timeout })
  if (result.error) throw result.error
  if (result.status !== 0) process.exit(result.status ?? 1)
}
run([path.join(root, 'node_modules', 'typescript', 'bin', 'tsc'), '-p', path.join(root, 'sdk', 'tsconfig.json')], root)
run(['--test', path.join(root, 'sdk', 'test.cjs')], directory)
run([path.join(root, 'node_modules', 'typescript', 'bin', 'tsc'), '-p', path.join(root, 'server', 'tsconfig.json')], root)
if (process.argv.includes('--backup-diagnostics')) {
  env.SHORELINE_BACKUP_DIAGNOSTICS = 'true'
  // Match the real runner's credential-free environment while streaming individual operations.
  run(['--test', '--test-isolation=none', '--test-reporter=spec', path.join(dist, 'deployment-config.test.js')], directory)
  process.exit(0)
}
run([path.join(dist, 'system.test.js')], directory)
const cases = readdirSync(dist).filter(name => name.endsWith('.test.js') && !['system.test.js', 'compliance.test.js'].includes(name))
// Bound each isolated file, rather than the aggregate duration of the whole
// suite. A busy workstation must not lose its remaining checks after 10 minutes.
for (const name of cases) run(['--test', path.join(dist, name)], directory, env, 180_000)
run(['--test', path.join(root, 'desktop', 'backend.test.cjs')], directory)
run(['--test', path.join(root, 'scripts', 'tar-compat.test.cjs')], directory)
