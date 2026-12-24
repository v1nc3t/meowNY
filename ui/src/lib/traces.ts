// What the pages keep on this device about the data or the person, outside the vault. Preferences (theme, language, text size, the time and
// the period of reminders) are not here: they say nothing about either.

/** About the data: a category id, the days it was notified, and the friends it reminded about. */
const OF_THE_DATA = ['bill-category', 'due-notified', 'debt-reminded', 'debt-dismissed']
/** What the person called themselves and this device. */
const OF_THE_PERSON = ['bill-sender-name', 'device-name']

function forget(keys: readonly string[]): void {
  try {
    for (const key of keys) localStorage.removeItem(key)
  } catch {
    // Nothing was stored.
  }
}

/** All data is new (erased, created or restored): what was kept about the old data goes. */
export function forgetDataTraces(): void {
  forget(OF_THE_DATA)
}

/** All data was erased: the names go too. A new or a restored vault keeps them, for it is the same person. */
export function forgetPersonTraces(): void {
  forget(OF_THE_PERSON)
}
