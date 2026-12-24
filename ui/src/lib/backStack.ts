/** What the stack needs of the browser: `window`, or a stand-in in a test. */
type Browser = {
  history: Pick<History, 'state' | 'pushState' | 'back'>
  addEventListener: (type: 'popstate', listener: () => void) => void
  setTimeout: (run: () => void, ms: number) => unknown
}

/**
 * Makes the Back of a phone close the dialog or menu on top instead of leaving the page under it. While any is open, the history holds one
 * more entry for the same address; Back takes that entry away, and the one on top is told to close. When the last one closes by itself, the
 * entry is taken away again. A menu that opens a page replaces the entry (`replace` on its links), so Back from there is right too.
 */
export function backStack(browser: Browser) {
  const layers: { close: () => void }[] = []
  // the entry is being taken away by us, so the popstate that follows closes nothing
  let leaving = false
  let entry = false
  let planned = false
  const onTop = () => Boolean((browser.history.state as { layer?: boolean } | null)?.layer)

  function settle() {
    planned = false
    if (leaving) return
    // a page was opened from the dialog: its entry is on top of ours, or in its place
    if (entry && !onTop()) entry = false
    if (layers.length > 0 && !entry) {
      // the router's own state stays in it: it is the same page
      browser.history.pushState({ ...browser.history.state, layer: true }, '')
      entry = true
    } else if (layers.length === 0 && entry) {
      leaving = true
      browser.history.back()
    }
  }

  // Later, so that one dialog closing as another opens (a menu line that opens a form) keeps the entry.
  function plan() {
    if (planned) return
    planned = true
    browser.setTimeout(settle, 0)
  }

  browser.addEventListener('popstate', () => {
    if (leaving) {
      leaving = false
      entry = false
      plan()
      return
    }
    if (!entry || onTop()) return
    entry = false
    layers[layers.length - 1]?.close()
    // the ones under it, or one that refused to close, get an entry again
    plan()
  })

  return {
    /** Something opened: `close` is called when Back is pressed while it is on top. Gives back what to call when it has closed. */
    open(close: () => void): () => void {
      const layer = { close }
      layers.push(layer)
      plan()
      return () => {
        layers.splice(layers.indexOf(layer), 1)
        plan()
      }
    },
  }
}
