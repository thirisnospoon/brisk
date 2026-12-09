// Litebrisk IDE test runner reporter for Vitest: reports progress as JSON lines to $LITEBRISK_IDE_TEST_EVENTS,
// in the same events as the pytest plugin (session, collected, start, finish, done).
// Vitest 3 and later call the onTestCase* hooks; Vitest 1 and 2 only the older onCollected /
// onTaskUpdate / onFinished ones, which are used when the newer ones never come.
import { appendFileSync } from 'node:fs'
import { isAbsolute, relative, resolve, sep } from 'node:path'

const OUT = process.env.LITEBRISK_IDE_TEST_EVENTS
const ANSI = /\x1b\[[0-9;?]*[A-Za-z]/g

function emit(ev) {
  if (OUT) appendFileSync(OUT, JSON.stringify(ev) + '\n')
}

function plain(s) {
  return String(s ?? '').replace(ANSI, '')
}

/** A serialized Vitest error as text: the message, the diff, then the source-mapped stack. */
export function errorText(e) {
  if (!e) return ''
  if (typeof e !== 'object') return plain(e)
  const head = `${e.name || 'Error'}: ${plain(e.message)}`
  const parts = [head]
  if (e.diff) parts.push('', plain(e.diff))
  if (Array.isArray(e.stacks) && e.stacks.length) {
    parts.push('', ...e.stacks.map((s) => `    at ${s.method || '<anonymous>'} (${s.file}:${s.line}:${s.column})`))
  } else if (e.stack) {
    const stack = plain(e.stack)
    parts.push('', stack.startsWith(head) ? stack.slice(head.length).replace(/^\n/, '') : stack)
  }
  return parts.join('\n').trimEnd()
}

export default class LitebriskVitestReporter {
  constructor() {
    this.root = process.cwd()
    this.modern = false
    this.logs = new Map()
    this.collected = new Map()
    this.finished = new Set()
    this.failed = false
  }

  onInit(ctx) {
    this.ctx = ctx
    this.root = ctx?.config?.root || process.cwd()
    emit({ event: 'session', rootdir: this.root })
  }

  file(path) {
    return isAbsolute(path) ? resolve(path) : resolve(this.root, path)
  }

  id(file, names) {
    return [relative(this.root, this.file(file)).split(sep).join('/'), ...names].join('::')
  }

  /** Left out by `-t` (Vitest reports those as skipped): not shown at all, as in PyCharm. */
  excluded(file, names) {
    const p = this.ctx?.config?.testNamePattern
    if (!p) return false
    const re = p instanceof RegExp ? new RegExp(p.source, p.flags.replace('g', '')) : new RegExp(String(p))
    const rel = relative(this.root, file).split(sep).join('/')
    return ![names.join(' > '), `${rel} > ${names.join(' > ')}`, names.join(' ')].some((n) => re.test(n))
  }

  item(file, names, line) {
    return { id: this.id(file, names), file, line: line ?? null, excluded: this.excluded(file, names) }
  }

  collect(tests) {
    const fresh = tests.filter((t) => !t.excluded && !this.collected.has(t.id))
    for (const t of fresh) this.collected.set(t.id, t)
    if (fresh.length) emit({ event: 'collected', tests: fresh.map(({ id, file, line }) => ({ id, file, line })) })
  }

  finish(id, outcome, duration, message, key) {
    if (this.finished.has(id)) return
    this.finished.add(id)
    if (outcome === 'failed') this.failed = true
    const output = this.logs.get(key) || ''
    emit({ event: 'finish', id, outcome, duration: (duration || 0) / 1000, message, output })
  }

  done() {
    // Tests that never reported (skipped or todo in some versions) end as skipped.
    for (const id of this.collected.keys()) this.finish(id, 'skipped', 0, '')
    emit({ event: 'done', exitstatus: this.failed ? 1 : 0 })
  }

  onUserConsoleLog(log) {
    if (!log?.taskId) return
    const name = log.type === 'stderr' ? 'stderr' : 'stdout'
    this.logs.set(log.taskId, (this.logs.get(log.taskId) || '') + `----- ${name} -----\n${plain(log.content)}`)
  }

  // --- Vitest 3 and later ------------------------------------------------------------------

  onTestRunStart() {
    this.modern = true
  }

  caseNames(t) {
    const names = [t.name]
    for (let p = t.parent; p && p.type === 'suite'; p = p.parent) names.unshift(p.name)
    return names
  }

  caseItem(t) {
    return this.item(this.file(t.module.moduleId), this.caseNames(t), t.location?.line)
  }

  onTestModuleCollected(mod) {
    this.collect([...mod.children.allTests()].map((t) => this.caseItem(t)))
  }

  onTestCaseReady(t) {
    const item = this.caseItem(t)
    if (item.excluded) return
    this.collect([item])
    emit({ event: 'start', id: item.id })
  }

  onTestCaseResult(t) {
    const item = this.caseItem(t)
    if (item.excluded) return
    this.collect([item])
    const r = t.result()
    const outcome = r.state === 'passed' ? 'passed' : r.state === 'failed' ? 'failed' : 'skipped'
    const message = (r.errors || []).map(errorText).join('\n\n') || (r.note ? plain(r.note) : '')
    this.finish(item.id, outcome, t.diagnostic()?.duration, message, t.id)
  }

  onTestModuleEnd(mod) {
    const errors = typeof mod.errors === 'function' ? mod.errors() : []
    if (errors.length) {
      this.failed = true
      emit({ event: 'collecterror', id: this.id(mod.moduleId, []), message: errors.map(errorText).join('\n\n') })
    }
  }

  onTestRunEnd(_modules, errors, reason) {
    if (reason === 'failed' || (errors && errors.length)) this.failed = true
    this.done()
  }

  // --- Vitest 1 and 2 ------------------------------------------------------------------------

  taskItem(task) {
    const names = [task.name]
    for (let s = task.suite; s && s !== task.file && s.type === 'suite' && s.name; s = s.suite) names.unshift(s.name)
    return this.item(this.file(task.file?.filepath || task.file?.name || ''), names, task.location?.line)
  }

  tests(task, out = []) {
    if (task.type === 'test' || task.type === 'custom') out.push(task)
    for (const c of task.tasks || []) this.tests(c, out)
    return out
  }

  onCollected(files) {
    if (this.modern) return
    for (const f of files || []) {
      this.collect(this.tests(f).map((t) => this.taskItem(t)))
      const errors = f.result?.errors || []
      if (errors.length) {
        this.failed = true
        emit({ event: 'collecterror', id: this.id(f.filepath, []), message: errors.map(errorText).join('\n\n') })
      }
    }
  }

  onTaskUpdate(packs) {
    if (this.modern) return
    for (const [id, result] of packs || []) {
      const task = this.ctx?.state?.idMap?.get(id)
      if (!task || !(task.type === 'test' || task.type === 'custom') || !result) continue
      const item = this.taskItem(task)
      if (item.excluded) continue
      this.collect([item])
      if (result.state === 'run') {
        emit({ event: 'start', id: item.id })
      } else if (result.state === 'pass' || result.state === 'fail' || result.state === 'skip' || result.state === 'todo') {
        const outcome = result.state === 'pass' ? 'passed' : result.state === 'fail' ? 'failed' : 'skipped'
        this.finish(item.id, outcome, result.duration, (result.errors || []).map(errorText).join('\n\n'), task.id)
      }
    }
  }

  onFinished(files, errors) {
    if (this.modern) return
    for (const f of files || []) {
      for (const t of this.tests(f)) {
        const r = t.result
        const item = this.taskItem(t)
        if (!r || item.excluded) continue
        const outcome = r.state === 'pass' ? 'passed' : r.state === 'fail' ? 'failed' : 'skipped'
        this.finish(item.id, outcome, r.duration, (r.errors || []).map(errorText).join('\n\n'), t.id)
      }
    }
    if (errors && errors.length) this.failed = true
    this.done()
  }
}
