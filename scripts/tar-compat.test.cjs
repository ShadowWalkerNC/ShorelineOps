const assert = require('node:assert/strict')
const fs = require('node:fs')
const { createRequire } = require('node:module')
const os = require('node:os')
const path = require('node:path')
const { Readable } = require('node:stream')
const { pipeline } = require('node:stream/promises')
const test = require('node:test')

const server = createRequire(path.join(__dirname, '../server/package.json'))
const sqlite = createRequire(server.resolve('sqlite3/package.json'))
const gyp = createRequire(sqlite.resolve('node-gyp/package.json'))
const tar = sqlite('tar')

function folder(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'shoreline-archive-'))
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }))
  return dir
}

test('SQLite can remove VERSION immediately after synchronous extraction', async t => {
  const src = folder(t)
  const cwd = folder(t)
  const file = path.join(cwd, 'sqlite.tar.gz')
  fs.writeFileSync(path.join(src, 'VERSION'), 'fixture')
  await tar.create({ file, gzip: true, portable: true, cwd: src }, ['VERSION'])
  tar.extract({ sync: true, file, cwd })
  fs.unlinkSync(path.join(cwd, 'VERSION'))
})

test('node-gyp can stream filtered headers and wait for completed extraction', async t => {
  const src = folder(t)
  const cwd = folder(t)
  const file = path.join(cwd, 'headers.tar.gz')
  fs.writeFileSync(path.join(src, 'test.h'), 'header')
  fs.writeFileSync(path.join(src, 'skip.txt'), 'ignored')
  await tar.create({ file, gzip: true, cwd: src, prefix: 'headers' }, ['test.h', 'skip.txt'])
  const options = { cwd, strip: 1, filter: name => name.endsWith('.h') }
  await pipeline(fs.createReadStream(file), gyp('tar').extract(options))
  assert.equal(fs.readFileSync(path.join(cwd, 'test.h'), 'utf8'), 'header')
  assert.equal(fs.existsSync(path.join(cwd, 'skip.txt')), false)
  await assert.rejects(pipeline(
    Readable.from([Buffer.from('invalid archive')]),
    gyp('tar').extract({ cwd, strict: true })
  ))
})
