import { useEffect, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { vault } from '../../vault/api'
import { isServed } from '../../api/served'
import { useT } from '../../i18n/context'
import { UPDATE_URL } from '../../components/AppFooter'
import { Button } from '../../components/ui/button'
import { Actions, Row, Rows } from './layout'

const SERVER_COMMAND = 'docker compose pull && docker compose up -d'
const INSTALL_COMMAND = 'curl -fsSL https://v1nc3t.github.io/meowNY/install.sh | sh'
const STEPS = ['update.step1', 'update.step2', 'update.step3', 'update.step4'] as const

type State = { at: 'idle' } | { at: 'running'; step: number } | { at: 'current' } | { at: 'installed' } | { at: 'failed'; step: number }

/** Which version this is, and the button that gets the latest one. The computer runs its installer; a phone opens the download page. */
export function AboutSection({ phone }: { phone: boolean }) {
  const t = useT()
  const [state, setState] = useState<State>({ at: 'idle' })

  useEffect(() => {
    if (phone || isServed()) return
    const stop = listen<number>('update-step', ({ payload }) => setState((now) => (now.at === 'running' ? { at: 'running', step: payload } : now)))
    return () => void stop.then((unlisten) => unlisten())
  }, [phone])

  async function update() {
    setState({ at: 'running', step: 1 })
    try {
      const outcome = await vault.updateApp()
      setState({ at: outcome })
    } catch {
      setState((now) => ({ at: 'failed', step: now.at === 'running' ? now.step : 1 }))
    }
  }

  const version = (
    <Rows>
      <Row label={t('update.version')}>{__APP_VERSION__}</Row>
    </Rows>
  )

  if (isServed()) {
    return (
      <div className="settings-form">
        {version}
        <p>{t('update.server')}</p>
        <code className="settings-command">{SERVER_COMMAND}</code>
      </div>
    )
  }
  if (phone) {
    return (
      <div className="settings-form">
        {version}
        <Actions>
          <Button asChild>
            <a href={UPDATE_URL} target="_blank" rel="noreferrer">
              {t('update.download')}
            </a>
          </Button>
        </Actions>
      </div>
    )
  }
  return (
    <div className="settings-form">
      {version}
      <div role="status">
        {state.at === 'running' ? <p>{t(STEPS[Math.min(Math.max(state.step, 1), STEPS.length) - 1])}</p> : null}
        {state.at === 'current' ? <p>{t('update.current')}</p> : null}
        {state.at === 'installed' ? <p>{t('update.installed')}</p> : null}
        {state.at === 'failed' ? <p>{t(state.step < 4 ? 'update.failedDownload' : 'update.failedInstall')}</p> : null}
      </div>
      {state.at === 'failed' && state.step === 4 ? <code className="settings-command">{INSTALL_COMMAND}</code> : null}
      <Actions>
        {state.at === 'installed' ? (
          <Button onClick={() => void vault.restartApp().catch(() => setState({ at: 'failed', step: 4 }))}>{t('update.restart')}</Button>
        ) : (
          <Button disabled={state.at === 'running'} onClick={() => void update()}>
            {t('update.start')}
          </Button>
        )}
      </Actions>
    </div>
  )
}
