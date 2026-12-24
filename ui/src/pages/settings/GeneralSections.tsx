import { useEffect, useRef, useState, type FormEvent } from 'react'
import { errorText, vault, type LockPrefs } from '../../vault/api'
import { currencyLabel } from '../../api/currencies'
import { formatExamples, localeOptions, zoneOptions } from '../../api/locales'
import { useI18n } from '../../i18n/context'
import { languageOptions } from '../../i18n/languages'
import Dropdown from '../../components/Dropdown'
import { Button } from '../../components/ui/button'
import { lockChoices, nearestLockChoice, type Settings } from '../../vault/rules'
import { scheduleOnPhone } from '../../api/debtReminders'
import { cleanCategoryName } from '../../api/categories'
import { saveSenderName, senderName } from '../../lib/senderName'
import { parseTheme, saveTheme, savedTheme } from '../../lib/theme'
import { parseTextSize, saveTextSize, savedTextSize, TEXT_SIZE } from '../../lib/textSize'
import { parseTime, REMINDER_PERIODS, reminderEvery, reminderTime, remindersChanged, saveReminderEvery, saveReminderTime } from '../../lib/reminders'
import type { Say } from '../../hooks/toast'
import { Actions, Field, Row, Rows, SwitchRow } from './layout'

const PERIOD_LABELS = { 0: 'settings.debtEveryOff', 7: 'settings.scheduleWeekly', 14: 'settings.debtEveryTwoWeeks', 30: 'settings.scheduleMonthly' } as const

/** Language, number format, time zone and currency. */
export function RegionSection({
  settings,
  phone,
  onSaved,
  onChangeCurrency,
  currencyLocked,
  say,
}: {
  settings: Settings
  phone: boolean
  onSaved: (next: Settings) => void
  onChangeCurrency: () => void
  /** An account in another currency exists (archived too): the app's currency cannot be changed, and the button says why. */
  currencyLocked: boolean
  say: Say
}) {
  const { t, setLanguage } = useI18n()
  const [locale, setLocale] = useState(settings.locale)
  const [timezone, setTimezone] = useState(settings.timezone)
  const example = formatExamples(locale, settings.currency)

  async function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const next = { currency: settings.currency, locale, timezone, language: settings.language }
    try {
      await vault.saveSettings(next)
      onSaved(next)
      say(t('settings.saved'), 'success')
    } catch (error) {
      say(errorText(error), 'error')
    }
  }

  // The language applies at once, as the theme does; the other choices wait for "save".
  async function onLanguage(language: Settings['language']) {
    const next = { ...settings, language }
    try {
      await vault.saveSettings(next)
      onSaved(next)
      setLanguage(language)
    } catch (error) {
      say(errorText(error), 'error')
    }
  }

  return (
    <form className="settings-form" onSubmit={onSubmit}>
      <Rows>
        <Field>
          <Dropdown label={t('settings.language')} value={settings.language} options={languageOptions} onChange={(language) => void onLanguage(language)} />
        </Field>
        <Row label={t('settings.format')}>
          <Dropdown compact label={t('settings.format')} value={locale} options={localeOptions(locale)} onChange={setLocale} />
        </Row>
        {/* what the choice looks like, one value to a row */}
        <Row label={t('tx.amount')}>
          <span className="settings-value">{example.amount}</span>
        </Row>
        <Row label={t('report.date')}>
          <span className="settings-value">{example.date}</span>
        </Row>
        <Field>
          <Dropdown label={t('settings.timezone')} value={timezone} options={zoneOptions(timezone)} onChange={setTimezone} />
        </Field>
        <Row label={t('settings.currency')}>
          <span className="settings-value">{currencyLabel(settings.currency)}</span>
          {phone ? null : (
            <Button variant="outline" size="sm" disabled={currencyLocked} onClick={onChangeCurrency}>
              {t('common.change')}
            </Button>
          )}
        </Row>
      </Rows>
      <Actions>
        <Button type="submit">{t('common.save')}</Button>
      </Actions>
    </form>
  )
}

/** The theme and text size are this device's and apply at once, on the phone as well. */
export function AppearanceSection() {
  const { t } = useI18n()
  const [theme, setTheme] = useState(savedTheme)
  const [textSize, setTextSize] = useState(savedTextSize)
  const rangeRef = useRef<HTMLInputElement>(null)

  // The size applies when the slider is let go (the native change event): applied while dragging, the page and the slider would resize under the pointer.
  useEffect(() => {
    const range = rangeRef.current
    if (!range) return
    const apply = () => saveTextSize(parseTextSize(range.value))
    range.addEventListener('change', apply)
    return () => range.removeEventListener('change', apply)
  }, [])

  return (
    <Rows>
      <Field>
        <Dropdown
          label={t('settings.theme')}
          value={theme}
          options={[
            { value: 'system', label: t('settings.themeSystem') },
            { value: 'light', label: t('settings.themeLight') },
            { value: 'dark', label: t('settings.themeDark') },
          ]}
          onChange={(value) => {
            const next = parseTheme(value)
            saveTheme(next)
            setTheme(next)
          }}
        />
      </Field>
      <Row label={t('settings.textSize')}>
        <input
          ref={rangeRef}
          type="range"
          className="settings-range"
          aria-label={t('settings.textSize')}
          aria-valuetext={`${textSize}%`}
          min={TEXT_SIZE.min}
          max={TEXT_SIZE.max}
          step={TEXT_SIZE.step}
          value={textSize}
          onChange={(event) => setTextSize(Number(event.target.value))}
        />
        <span className="settings-value is-figure">{textSize}%</span>
      </Row>
    </Rows>
  )
}

export function AppLockSection({ prefs, phone, onSaved, say }: { prefs: LockPrefs; phone: boolean; onSaved: (next: LockPrefs) => void; say: Say }) {
  const { t } = useI18n()
  const [lockAfter, setLockAfter] = useState(() => String(nearestLockChoice(prefs.lock_after_secs, lockChoices(phone))))

  async function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const form = new FormData(event.currentTarget)
    const next: LockPrefs = {
      lock_after_secs: Number(form.get('lock_after')),
      // A phone has no window to minimise or close: what is stored stays.
      lock_on_minimize: phone ? prefs.lock_on_minimize : form.get('lock_on_minimize') === 'on',
      lock_on_close: phone ? prefs.lock_on_close : form.get('lock_on_close') === 'on',
    }
    try {
      await vault.saveLockPrefs(next)
      onSaved(next)
      say(t('settings.saved'), 'success')
    } catch (error) {
      say(errorText(error), 'error')
    }
  }

  return (
    <form className="settings-form" onSubmit={onSubmit}>
      <Rows>
        <Field>
          <Dropdown
            label={t('settings.lockAfter')}
            name="lock_after"
            value={lockAfter}
            options={lockChoices(phone).map((choice) => ({ value: String(choice.seconds), label: t(choice.labelKey) }))}
            onChange={setLockAfter}
          />
        </Field>
        {phone ? null : (
          <>
            <SwitchRow label={t('settings.lockMinimized')} name="lock_on_minimize" defaultChecked={prefs.lock_on_minimize} />
            <SwitchRow label={t('settings.lockClosed')} name="lock_on_close" defaultChecked={prefs.lock_on_close} />
          </>
        )}
      </Rows>
      <Actions>
        <Button variant="outline" onClick={() => void vault.lock().then(() => window.location.reload())}>
          {t('settings.lockNow')}
        </Button>
        <Button type="submit">{t('common.save')}</Button>
      </Actions>
    </form>
  )
}

/** The time of day and the period of the debt reminders, as two rows. Settings and the debts page's notifications share them. */
export function DebtReminderFields({ phone, say }: { phone: boolean; say: Say }) {
  const { t } = useI18n()
  const [reminderAt, setReminderAt] = useState(reminderTime)
  const [debtEvery, setDebtEvery] = useState(() => String(reminderEvery()))

  return (
    <>
      <Field>
        <label>
          {t('settings.reminderTime')}
          <input
            type="time"
            value={reminderAt}
            onChange={(event) => {
              setReminderAt(event.target.value)
              // the time of a reminder is this device's: kept here, and the phone hands the system the new time
              if (parseTime(event.target.value)) {
                saveReminderTime(event.target.value)
                remindersChanged()
              }
            }}
          />
        </label>
      </Field>
      <Field>
        <Dropdown
          label={t('settings.debtEvery')}
          value={debtEvery}
          options={REMINDER_PERIODS.map((days) => ({ value: String(days), label: t(PERIOD_LABELS[days]) }))}
          onChange={(value) => {
            setDebtEvery(value)
            // the period is this device's, like the time of day: kept here, and the phone hands the system the new days
            saveReminderEvery(Number(value))
            if (phone) {
              void scheduleOnPhone().then((result) => {
                if (result === 'denied') say(t('debts.remindDenied'), 'warning')
              })
            } else {
              remindersChanged()
            }
          }}
        />
      </Field>
    </>
  )
}

export function NotificationsSection({ notifyDue, phone, onNotify, say }: { notifyDue: boolean; phone: boolean; onNotify: (on: boolean) => void; say: Say }) {
  const { t } = useI18n()

  return (
    <Rows>
      <SwitchRow label={t('settings.notifyDue')} checked={notifyDue} onChange={(event) => onNotify(event.target.checked)} />
      <DebtReminderFields phone={phone} say={say} />
    </Rows>
  )
}

/** The name a friend sees, for the code of a shared bill. It stays on this device. */
export function FriendNameSection({ say }: { say: Say }) {
  const { t } = useI18n()
  const [name, setName] = useState(senderName)

  return (
    <form
      className="settings-form"
      onSubmit={(event) => {
        event.preventDefault()
        // the rule of a friend's name
        const clean = cleanCategoryName(name)
        if (!clean) return say(t('debts.errorName'), 'error')
        saveSenderName(clean)
        setName(clean)
        say(t('settings.saved'), 'success')
      }}
    >
      <Rows>
        <Field>
          <label>
            {t('code.senderAsk')}
            <input value={name} maxLength={50} autoComplete="name" onChange={(event) => setName(event.target.value)} />
          </label>
        </Field>
      </Rows>
      <Actions>
        <Button type="submit">{t('common.save')}</Button>
      </Actions>
    </form>
  )
}
