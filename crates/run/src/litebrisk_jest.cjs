// Litebrisk IDE test runner reporter for Jest: reports progress as JSON lines to $LITEBRISK_IDE_TEST_EVENTS,
// in the same events as the pytest plugin (session, collected, start, finish, done).
// Jest 29 and later report each test as it starts and ends; older ones only per file, which
// onTestResult covers.
'use strict'
const fs = require('node:fs')
const path = require('node:path')

const OUT = process.env.LITEBRISK_IDE_TEST_EVENTS
const ANSI = /\x1b\[[0-9;?]*[A-Za-z]/g

function emit(ev) {
  if (OUT) fs.appendFileSync(OUT, JSON.stringify(ev) + '\n')
}

function plain(s) {
  return String(s == null ? '' : s).replace(ANSI, '')
}

function outcomeOf(status) {
  if (status === 'passed') return 'passed'
  if (status === 'failed') return 'failed'
  return 'skipped'
}

class LitebriskJestReporter {
  constructor(globalConfig) {
    this.root = (globalConfig && globalConfig.rootDir) || process.cwd()
    const p = globalConfig && globalConfig.testNamePattern
    this.pattern = p ? new RegExp(p, 'i') : null
    this.collected = new Set()
    this.finished = new Set()
  }

  id(file, r) {
    const rel = path.relative(this.root, file).split(path.sep).join('/')
    return [rel, ...(r.ancestorTitles || []), r.title].join('::')
  }

  /** Left out by `-t` (Jest reports those as skipped): not shown at all, as in PyCharm. */
  excluded(r) {
    return !!this.pattern && !this.pattern.test([...(r.ancestorTitles || []), r.title].join(' '))
  }

  collect(file, r) {
    const id = this.id(file, r)
    const line = r.location && r.location.line ? r.location.line : null
    // Sent again once the location is known: the tree takes the line from the last one.
    if (!this.collected.has(id) || line) emit({ event: 'collected', tests: [{ id, file, line }] })
    this.collected.add(id)
    return id
  }

  onRunStart() {
    emit({ event: 'session', rootdir: this.root })
  }

  onTestCaseStart(test, info) {
    if (this.excluded(info)) return
    const id = this.collect(test.path, info)
    emit({ event: 'start', id })
  }

  finish(file, r) {
    if (this.excluded(r)) return
    const id = this.collect(file, r)
    if (this.finished.has(id)) return
    this.finished.add(id)
    const message = (r.failureMessages || []).map(plain).join('\n\n')
    emit({ event: 'finish', id, outcome: outcomeOf(r.status), duration: (r.duration || 0) / 1000, message, output: '' })
  }

  onTestCaseResult(test, r) {
    this.finish(test.path, r)
  }

  onTestResult(test, result) {
    for (const r of result.testResults || []) this.finish(test.path, r)
    // A file that failed to run at all (a syntax error, a failing import).
    if (result.testExecError || (result.failureMessage && !(result.testResults || []).length)) {
      const rel = path.relative(this.root, test.path).split(path.sep).join('/')
      const e = result.testExecError
      emit({ event: 'collecterror', id: rel, message: plain(result.failureMessage || (e && (e.stack || e.message)) || 'The test file failed to run') })
    }
  }

  onRunComplete(_contexts, results) {
    const failed = results && (results.numFailedTests > 0 || results.numRuntimeErrorTestSuites > 0 || results.numFailedTestSuites > 0)
    emit({ event: 'done', exitstatus: failed ? 1 : 0 })
  }

  getLastError() {}
}

module.exports = LitebriskJestReporter
