// sqlite3 6 and node-gyp 12 still call the tar 7 extraction API.
// Delegate all parsing, filtering and path validation to the patched library.
const { PassThrough, Writable } = require('node:stream')
const tar = require('tar-v8')

function extract({ sync, ...options }, files) {
  if (sync) return tar.extractSync(options, files)
  if (options.file || options.input) return tar.extract(options, files)

  // node-gyp pipes headers into the returned writable. Its pipeline must
  // wait for extraction, including any asynchronous filesystem errors.
  const input = new PassThrough()
  const done = tar.extract({ ...options, input }, files)
  const sink = new Writable({
    write(chunk, encoding, callback) {
      input.write(chunk, encoding, callback)
    },
    final(callback) {
      input.end()
      done.then(() => callback(), callback)
    },
    destroy(error, callback) {
      input.destroy()
      callback(error)
    }
  })
  done.catch(error => sink.destroy(error))
  return sink
}

module.exports = { ...tar, extract, x: extract }
