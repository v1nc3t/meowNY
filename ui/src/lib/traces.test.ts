import assert from 'node:assert/strict'
import { afterEach, beforeEach, test } from 'node:test'
import { dismissedDays, notifiedDays, reminderTime, saveDismissedDays, saveNotifiedDays, saveReminderTime } from './reminders.ts'
import { saveSenderName, senderName } from './senderName.ts'
import { forgetDataTraces, forgetPersonTraces } from './traces.ts'

let data = new Map<string, string>()
const storage = {
  getItem: (key: string) => data.get(key) ?? null,
  setItem: (key: string, value: string) => void data.set(key, value),
  removeItem: (key: string) => void data.delete(key),
}

beforeEach(() => {
  data = new Map([['ui-theme', 'dark'], ['bill-category', '7'], ['due-notified', '2026-12-24'], ['device-name', 'my phone']])
  Object.defineProperty(globalThis, 'localStorage', { value: storage, configurable: true })
  saveNotifiedDays({ 3: '2026-12-24' })
  saveDismissedDays({ 3: '2026-12-24' })
  saveSenderName('Ana')
  saveReminderTime('10:30')
})

afterEach(() => {
  Reflect.deleteProperty(globalThis, 'localStorage')
})

test('new data forgets the friends and the category, and keeps the names and the preferences', () => {
  forgetDataTraces()
  assert.deepEqual(notifiedDays(), {})
  assert.deepEqual(dismissedDays(), {})
  assert.equal(senderName(), 'Ana')
  assert.deepEqual([...data.keys()].sort(), ['bill-sender-name', 'debt-reminder-time', 'device-name', 'ui-theme'])
})

test('erased data forgets the names too, and keeps the preferences', () => {
  forgetDataTraces()
  forgetPersonTraces()
  assert.equal(senderName(), '')
  assert.equal(reminderTime(), '10:30')
  assert.deepEqual([...data.keys()].sort(), ['debt-reminder-time', 'ui-theme'])
})

test('storage that cannot be used is no fault', () => {
  Reflect.deleteProperty(globalThis, 'localStorage')
  assert.doesNotThrow(forgetDataTraces)
  assert.doesNotThrow(forgetPersonTraces)
})
