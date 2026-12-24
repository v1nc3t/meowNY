import { useEffect, useState, type FormEvent } from 'react'
import { categories as categoriesApi, type Category } from '../api/categories'
import { debts, ENTRY_KINDS, type EntryKind, type EntryOfLine, type Person } from '../api/debts'
import { errorText } from '../api/invoke'
import { useAccounts } from '../hooks/useAccounts'
import { useAttachments } from '../hooks/useAttachments'
import { useToast } from '../hooks/toast'
import { useT } from '../i18n/context'
import { accountChoice, rememberAccount } from '../lib/accountsView'
import { amountString } from '../lib/money'
import AccountField from './AccountField'
import AttachArea from './AttachArea'
import DatePicker from './DatePicker'
import Dropdown from './Dropdown'
import FriendNameModal from './FriendNameModal'
import Modal, { modalFormId } from './Modal'

/**
 * Money lent, borrowed or paid back, as an entry in a friend's ledger. Adding one that was borrowed can also add the person's share to
 * their expenses in the same step ("someone else paid"). Documents (a loan note, an invoice) are attached here. With more than one
 * account the dialog asks which one the money left or reached, so a repayment in cash goes to the cash account.
 */
export default function EntryModal({
  entry,
  kind: firstKind,
  personId: firstPerson,
  today,
  onClose,
  onSaved,
}: {
  /** The entry to change; none for a new one. */
  entry: EntryOfLine | null
  /** The kind a new entry starts as. */
  kind?: EntryKind
  /** The friend a new entry starts with. */
  personId?: string
  today: string
  onClose: () => void
  /** Told when the entry is saved, with the names of the files that could not be attached to a new one. */
  onSaved: (notAttached: string[]) => void
}) {
  const t = useT()
  const [friends, setFriends] = useState<Person[]>([])
  const [expenseCategories, setExpenseCategories] = useState<Category[]>([])
  const [personId, setPersonId] = useState(entry?.personId ?? firstPerson ?? '')
  const [kind, setKind] = useState<EntryKind>(entry?.kind ?? firstKind ?? 'LENT')
  const [date, setDate] = useState(entry?.date ?? today)
  const [alsoExpense, setAlsoExpense] = useState(false)
  const [categoryId, setCategoryId] = useState('')
  const [addingFriend, setAddingFriend] = useState(false)
  // The account: the one picked, else the entry's own, else (a new entry) the last one used. An entry whose account the statement did
  // not say has no field and keeps its account.
  const accounts = useAccounts()
  const [account, setAccount] = useState<string | null>(null)
  const choice = accountChoice(entry && !entry.accountId ? null : accounts, account, entry?.accountId, true)
  const say = useToast()
  const [pending, setPending] = useState(false)
  // The documents of an entry that exists are stored and linked at once; those of one being made wait for it to be saved.
  const attachments = useAttachments(entry ? { kind: 'ledger_entry', id: entry.id } : null)

  useEffect(() => {
    let cancelled = false
    // an entry that exists may belong to a friend who was removed from the list
    void Promise.all([debts.people(entry !== null), categoriesApi.list('EXPENSE')]).then(
      ([people, expense]) => {
        if (cancelled) return
        setFriends(people)
        setExpenseCategories(expense)
      },
      (failure) => {
        if (!cancelled) say(errorText(failure), 'error')
      },
    )
    return () => {
      cancelled = true
    }
  }, [entry, say])

  const friendOptions = friends.map((friend) => ({ value: friend.id, label: friend.name }))

  async function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (pending) return
    const form = new FormData(event.currentTarget)
    const amount = amountString(String(form.get('amount') ?? ''), false)
    const note = String(form.get('note') ?? '').trim()
    const expenseName = String(form.get('expenseName') ?? '').trim()
    if (!personId || !date) {
      say(t('debts.errorRequired'), 'error')
      return
    }
    if (!amount) {
      say(t('tx.errorAmount'), 'error')
      return
    }
    const withExpense = !entry && kind === 'BORROWED' && alsoExpense
    if (withExpense && (!expenseName || !categoryId)) {
      say(t('debts.errorExpense'), 'error')
      return
    }
    setPending(true)
    let notAttached: string[] = []
    try {
      if (entry) {
        await debts.updateEntry(entry.id, { personId, kind, amount, date, note: note || null, ...(choice.send ? { accountId: choice.send } : {}) })
      } else {
        const created = await debts.addEntry(
          { personId, kind, amount, date, ...(note ? { note } : {}), ...(choice.send ? { accountId: choice.send } : {}) },
          withExpense ? { name: expenseName, categoryId } : undefined,
        )
        notAttached = await attachments.commit({ kind: 'ledger_entry', id: created.id })
      }
    } catch (failure) {
      say(errorText(failure), 'error')
      return
    } finally {
      setPending(false)
    }
    if (choice.shown) rememberAccount(choice.value)
    if (notAttached.length === 0) say(t('settings.saved'), 'success')
    onSaved(notAttached)
  }

  return (
    <>
      <Modal title={entry ? t('debts.entryEditTitle') : kind === 'LENT' ? t('debts.lent') : kind === 'BORROWED' ? t('debts.borrowed') : t('debts.entryAddTitle')} pending={pending} onClose={onClose}>
        <form id={modalFormId} onSubmit={(event) => void onSubmit(event)}>
          <Dropdown
            label={t('debts.friend')}
            value={personId}
            options={friendOptions}
            onChange={setPersonId}
            placeholder={t('debts.chooseFriend')}
            action={{ label: t('debts.addFriend'), onSelect: () => setAddingFriend(true) }}
          />
          <Dropdown
            label={t('debts.kind')}
            value={kind}
            options={ENTRY_KINDS.map((value) => ({ value, label: t(`debts.kind.${value}`) }))}
            onChange={(value) => setKind(value as EntryKind)}
          />
          <AccountField accounts={choice.shown ? accounts : null} value={choice.value} onChange={setAccount} mainOnly />
          <label>
            {t('tx.amount')}
            <input name="amount" required inputMode="decimal" defaultValue={entry?.amount ?? ''} autoComplete="off" />
          </label>
          <div className="tx-date-group">
            <span>{t('report.date')}</span>
            <DatePicker kind="date" value={date} label={t('report.date')} today={today} onChange={setDate} />
          </div>
          <label>
            {t('debts.note')}
            <textarea name="note" rows={3} maxLength={200} defaultValue={entry?.note ?? ''} autoComplete="off" />
          </label>
          {!entry && kind === 'BORROWED' ? (
            <>
              <label>
                <input type="checkbox" checked={alsoExpense} onChange={(event) => setAlsoExpense(event.target.checked)} />
                {t('debts.alsoExpense')}
              </label>
              {alsoExpense ? (
                <>
                  <label>
                    {t('debts.expenseName')}
                    <input name="expenseName" maxLength={50} autoComplete="off" />
                  </label>
                  <Dropdown
                    label={t('common.category')}
                    value={categoryId}
                    options={expenseCategories.map((category) => ({ value: category.id, label: category.name }))}
                    onChange={setCategoryId}
                    placeholder={t('tx.chooseCategory')}
                  />
                </>
              ) : null}
            </>
          ) : null}
        </form>
        <AttachArea bare attachments={attachments} />
      </Modal>
      {addingFriend ? (
        <FriendNameModal
          onClose={() => setAddingFriend(false)}
          onSaved={(person) => {
            setFriends((list) => [...list, person])
            setPersonId(person.id)
            setAddingFriend(false)
          }}
        />
      ) : null}
    </>
  )
}
