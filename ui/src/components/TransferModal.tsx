import { useState, type FormEvent } from 'react'
import type { Account } from '../api/accounts'
import { errorText } from '../api/invoke'
import { transfers as transfersApi, type Transfer } from '../api/transfers'
import { useToast } from '../hooks/toast'
import { useT } from '../i18n/context'
import {
  arrivalText,
  chooseSide,
  dialogNext,
  transferCurrencies,
  transferFieldsOf,
  transferFieldsOfRow,
  transferStart,
  transferSubmit,
  withArrival,
  type DialogState,
  type TransferFields,
} from '../lib/accountDialogs'
import { rememberAccount, transferOptions } from '../lib/accountsView'
import Icon from './NavIcon'
import Modal, { modalFormId } from './Modal'
import TransferInputs from './TransferInputs'
import { Button } from './ui/button'

/**
 * Money moved from one of the person's accounts to another: a new transfer, or one being changed. Choosing in one list the account the
 * other holds swaps the two, so the same account on both sides cannot be made. A side of an old transfer that is archived by now shows
 * as "name (archived)" and stays unless it is changed. Every account that is not archived is offered, a credit, loan or mortgage too: that is how
 * money reaches one by hand. The states are those of docs/accounts-design.md, section 5.4.
 */
export default function TransferModal({
  transfer,
  accounts,
  fromId,
  today,
  onClose,
  onSaved,
  onDelete,
}: {
  /** The transfer to change; none for a new one. */
  transfer: Transfer | null
  /** Every account, archived ones too. */
  accounts: Account[]
  /** The account a new transfer starts from: the one of the page it was asked on. */
  fromId?: string
  today: string
  onClose: () => void
  /** Told when the transfer is saved, even if the dialog was closed while saving. */
  onSaved: () => void
  /** Asked for the transfer being changed: the page asks "are you sure" and deletes it. */
  onDelete?: () => void
}) {
  const t = useT()
  const say = useToast()
  const [fields, setFields] = useState<TransferFields>(() => (transfer ? transferFieldsOfRow(transfer) : transferFieldsOf(transferStart(accounts, fromId), today)))
  const [state, setState] = useState<DialogState>('EDITING')
  // typing the amount of arrival makes it theirs; the others are plain
  const set = ({ arrives, ...rest }: Partial<Pick<TransferFields, 'amount' | 'date' | 'note'>> & { arrives?: string }) =>
    setFields((current) => (arrives === undefined ? { ...current, ...rest } : { ...withArrival(current, arrives), ...rest }))
  const choose = (side: 'from' | 'to', id: string) => setFields((current) => ({ ...current, ...chooseSide(current, side, id) }))
  // the accounts to choose from, and the sides the transfer was saved with if they are archived by now
  const options = transferOptions(accounts, t, [transfer?.fromAccountId, transfer?.toAccountId])
  const currencies = transferCurrencies(accounts, fields)

  async function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const step = transferSubmit(state, transfer, fields, accounts)
    if (step.do === 'ignore') return
    if (step.do === 'refuse') return say(t(step.error), 'error')
    if (step.do === 'close') return onClose()
    setState((current) => dialogNext(current, 'send'))
    try {
      if ('create' in step.request) await transfersApi.create(step.request.create)
      else await transfersApi.update(transfer?.id ?? '', step.request.patch)
    } catch (failure) {
      say(errorText(failure), 'error')
      setState((current) => dialogNext(current, 'error'))
      return
    }
    setState((current) => dialogNext(current, 'ok'))
    // the next new row starts in the account the money came from
    rememberAccount(fields.from)
    say(t('settings.saved'), 'success')
    onSaved()
  }

  return (
    <Modal
      title={transfer ? t('transfers.editTitle') : t('transfers.addTitle')}
      pending={state === 'SAVING'}
      onClose={onClose}
      // delete is at the left of the row of buttons, away from the two answers
      leading={
        transfer && onDelete ? (
          <Button variant="outline" className="row-danger" onClick={onDelete}>
            <Icon name="trash" className="btn-icon" />
            {t('common.delete')}
          </Button>
        ) : undefined
      }
    >
      <form id={modalFormId} onSubmit={(event) => void onSubmit(event)}>
        <TransferInputs
          from={fields.from}
          to={fields.to}
          amount={fields.amount}
          date={fields.date}
          note={fields.note}
          options={options}
          today={today}
          amountCode={currencies.amount}
          arrives={currencies.arrives ? { code: currencies.arrives, value: arrivalText(accounts, fields) } : null}
          onChoose={choose}
          onChange={set}
        />
      </form>
    </Modal>
  )
}
