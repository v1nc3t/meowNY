import { useCallback, useEffect, useState } from 'react'
import { whenText } from '../api/locales'
import { ApiError, errorText } from '../api/invoke'
import { cleanDeviceName, DEVICE_NAME_MAX, MODES, syncApi, type Mode, type Peer } from '../api/sync'
import { useDeviceName } from '../hooks/useDeviceName'
import { useToast } from '../hooks/toast'
import { useSyncStatus } from '../hooks/useSyncStatus'
import Dropdown from './Dropdown'
import { IconAction, Row, Table } from './RowParts'
import { Button } from './ui/button'
import { useT } from '../i18n/context'
import SyncStatusPanel from './SyncStatusPanel'
import { Actions, Field, Rows, Subtitle } from '../pages/settings/layout'

/**
 * Settings block of the desktop for the phone: add a phone (a code to scan, six digits to type), sync with it (a code to
 * scan every time), and forget a phone. Nothing here talks to a server; the phone connects to this computer on the home network.
 */
export default function PhoneSyncBlock({ locale, timezone }: { locale: string; timezone: string }) {
  const t = useT()
  const { status, refresh, cancel, acknowledge } = useSyncStatus()
  const [devices, setDevices] = useState<Peer[] | null>(null)
  const [name, setName] = useDeviceName('desktop')
  const [address, setAddress] = useState('')
  const [mode, setMode] = useState<Mode>('both')
  const [removing, setRemoving] = useState<string | null>(null)
  const say = useToast()

  const loadDevices = useCallback(() => {
    syncApi.devices().then(setDevices, (e) => say(errorText(e), 'error'))
  }, [say])

  useEffect(() => {
    loadDevices()
  }, [loadDevices])

  // A pairing adds a device and a sync moves its "last sync" time.
  const state = status.state
  useEffect(() => {
    if (state === 'done') loadDevices()
  }, [state, loadDevices])

  async function begin(pair: boolean) {
    const clean = cleanDeviceName(name)
    if (!clean) return say(t('sync.errorName'), 'error')
    try {
      await (pair ? syncApi.startPairing(clean, address) : syncApi.start(clean, address, mode))
    } catch (error) {
      say(error instanceof ApiError && error.code === 'invalid_input' && address.trim() !== '' ? t('sync.errorAddress') : errorText(error), 'error')
    }
    await refresh()
  }

  async function onRemove(deviceId: string) {
    try {
      await syncApi.removeDevice(deviceId)
      setRemoving(null)
      say(t('sync.removed'), 'success')
      loadDevices()
    } catch (error) {
      say(errorText(error), 'error')
    }
  }

  const idle = state === 'idle'

  return (
    <div className="settings-stack">
      <Subtitle>{t('sync.devices')}</Subtitle>
      {devices && devices.length === 0 && <p className="hint">{t('sync.noDevices')}</p>}
      {devices && devices.length > 0 && (
        <Table
          tidy
          className="device-table"
          heads={[t('common.name'), { label: t('sync.colPaired'), className: 'head-paired' }, t('sync.colSynced'), { label: t('sync.colWaiting'), className: 'is-end head-waiting' }, '']}
        >
          {devices.map((device) => (
            <Row
              key={device.deviceId}
              actions={<IconAction icon="trash" label={`${t('sync.remove')}: ${device.name}`} danger disabled={!idle || removing === device.deviceId} onClick={() => setRemoving(device.deviceId)} />}
              note={
                removing === device.deviceId ? (
                  <>
                    <span>{t('sync.removeAsk')}</span>
                    <span className="cell-answers">
                      <Button variant="destructive" size="sm" onClick={() => void onRemove(device.deviceId)}>
                        {t('sync.removeYes')}
                      </Button>
                      {/* The cancel button takes the focus, so that Enter again does not remove the phone. */}
                      <Button variant="outline" size="sm" autoFocus onClick={() => setRemoving(null)}>
                        {t('common.cancel')}
                      </Button>
                    </span>
                  </>
                ) : null
              }
            >
              <div className="cell-name">
                <span className="card-name" title={device.name}>
                  {device.name}
                </span>
              </div>
              <span className="cell-sub device-paired">{whenText(device.pairedAt, locale, timezone)}</span>
              <span className="cell-sub">{device.lastSyncAt ? whenText(device.lastSyncAt, locale, timezone) : t('sync.neverSynced')}</span>
              <span className="cell-sub-end device-waiting">{device.changesWaiting === null ? <span className="cell-none">—</span> : device.changesWaiting}</span>
            </Row>
          ))}
        </Table>
      )}
      {devices
        ?.filter((device) => device.currencyBehind)
        .map((device) => (
          <p className="warning" role="note" key={device.deviceId}>
            {t('sync.currencyBehind', { name: device.name })}
          </p>
        ))}

      {idle ? (
        <div className="settings-form">
          <Rows>
            <Field>
              <label>
                {t('sync.thisComputer')}
                <input value={name} onChange={(e) => setName(e.target.value)} maxLength={DEVICE_NAME_MAX} autoComplete="off" />
              </label>
            </Field>
            <Field>
              <details className="more-options">
                <summary>{t('sync.addressToggle')}</summary>
                <label>
                  {t('sync.addressLabel')}
                  <input value={address} onChange={(e) => setAddress(e.target.value)} placeholder="192.168.1.20" inputMode="decimal" autoComplete="off" spellCheck={false} />
                </label>
              </details>
            </Field>
            <Field>
              <Dropdown
                label={t('sync.mode')}
                value={mode}
                options={MODES.map((value) => ({ value, label: t(value === 'both' ? 'sync.modeBoth' : value === 'to_desktop' ? 'sync.modeToDesktop' : 'sync.modeToPhone') }))}
                onChange={(value) => setMode(MODES.find((m) => m === value) ?? 'both')}
              />
            </Field>
          </Rows>
          <Actions>
            <Button variant="outline" disabled={!devices || devices.length === 0} onClick={() => void begin(false)}>
              {t('sync.start')}
            </Button>
            <Button onClick={() => void begin(true)}>{t('sync.add')}</Button>
          </Actions>
        </div>
      ) : (
        <SyncStatusPanel
          status={status}
          side="desktop"
          onEnterCode={(code) => void syncApi.enterCode(code).then(refresh, (e) => say(errorText(e), 'error'))}
          onDecide={(choices) => void syncApi.decide(choices).then(refresh, (e) => say(errorText(e), 'error'))}
          onCancel={() => void cancel()}
          onDone={() => void acknowledge()}
        />
      )}
    </div>
  )
}
