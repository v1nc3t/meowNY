import assert from 'node:assert/strict'
import { test } from 'node:test'
import { backStack } from './backStack'

/** A browser with a history of its own; what it does later waits for `flush`, as the real one's does. */
function fakeBrowser() {
  const entries: { page: string; state: { layer?: boolean } | null }[] = [{ page: 'first', state: null }, { page: 'list', state: { idx: 1 } as object }]
  let at = 1
  let listener = () => {}
  const later: (() => void)[] = []
  const go = (page: string, state: object | null) => {
    entries.splice(at + 1)
    entries.push({ page, state })
    at++
  }
  const back = () => {
    at--
    listener()
  }
  return {
    history: {
      get state() {
        return entries[at].state
      },
      pushState: (state: object) => go(entries[at].page, state),
      back: () => void later.push(back),
    },
    addEventListener: (_: 'popstate', run: () => void) => void (listener = run),
    setTimeout: (run: () => void) => later.push(run),
    flush: () => {
      while (later.length > 0) later.shift()?.()
    },
    /** The person presses Back. */
    back() {
      back()
      this.flush()
    },
    replace: (page: string) => void (entries[at] = { page, state: null }),
    get page() {
      return entries[at].page
    },
    get depth() {
      return at
    },
  }
}

/** Something that opens and closes, and counts how often Back closed it. */
function dialog(stack: ReturnType<typeof backStack>) {
  const it = { closed: 0, done: () => {} }
  it.done = stack.open(() => {
    it.closed++
    it.done()
  })
  return it
}

test('Back closes the dialog and stays on the page', () => {
  const browser = fakeBrowser()
  const one = dialog(backStack(browser))
  browser.flush()
  browser.back()
  assert.equal(one.closed, 1)
  assert.equal(browser.page, 'list')
  browser.back()
  assert.equal(browser.page, 'first')
  assert.equal(one.closed, 1)
})

test('a dialog closed by its own button leaves nothing behind', () => {
  const browser = fakeBrowser()
  const one = dialog(backStack(browser))
  browser.flush()
  one.done()
  browser.flush()
  assert.equal(browser.depth, 1)
  assert.equal(one.closed, 0)
})

test('of two dialogs Back closes the one on top, then the other', () => {
  const browser = fakeBrowser()
  const stack = backStack(browser)
  const under = dialog(stack)
  browser.flush()
  const over = dialog(stack)
  browser.flush()
  browser.back()
  assert.deepEqual([under.closed, over.closed], [0, 1])
  browser.back()
  assert.deepEqual([under.closed, over.closed], [1, 1])
  assert.equal(browser.page, 'list')
})

test('a menu that opens a form keeps one entry for the two', () => {
  const browser = fakeBrowser()
  const stack = backStack(browser)
  const menu = dialog(stack)
  browser.flush()
  menu.done()
  const form = dialog(stack)
  browser.flush()
  browser.back()
  assert.equal(form.closed, 1)
  assert.equal(browser.page, 'list')
  assert.equal(browser.depth, 1)
})

test('a page opened from the menu is not left again, and Back goes to the page before', () => {
  const browser = fakeBrowser()
  const menu = dialog(backStack(browser))
  browser.flush()
  browser.replace('accounts')
  menu.done()
  browser.flush()
  assert.equal(browser.page, 'accounts')
  browser.back()
  assert.equal(browser.page, 'list')
})
