import { useMutation, useQuery } from '@tanstack/react-query'
import { useEffect, useState } from 'react'
import { toast } from 'sonner'

import { ServiceLinks, StorageDetails, SystemDetails } from '@/features/overview/system-panels'
import { LogViewer } from '@/features/runtime/log-viewer'
import { RuntimeControls, RuntimeDetail } from '@/features/runtime/runtime-controls'
import { runtimeError } from '@/features/runtime/runtime-model'
import { About, Appearance } from '@/features/settings/settings-panels'
import { t } from '@/shared/i18n/t'
import { applyTheme, useResolvedTheme } from '@/shared/lib/theme'
import { Alert, AlertDescription } from '@/shared/ui/alert'
import { Empty } from '@/shared/ui/empty'
import { Section } from '@/shared/ui/section'
import { Toaster } from '@/shared/ui/sonner'

import { useConnection, type ManagerState } from './manager-state'
import { Header, type Page } from './shell/header'
import { LoadState } from './shell/load-state'

/** Tells the plain DOM boot script and its loading state that the app is running. */
function signalMounted() {
  document.documentElement.dataset.appMounted = 'true'
  window.dispatchEvent(new Event('app:mounted'))
}

export function App({ manager }: { manager: ManagerState }) {
  const [page, setPage] = useState<Page>('overview')
  const theme = useResolvedTheme()
  const { status, authEnabled } = useConnection()
  const pollInterval = status === 'reconnecting' ? 5_000 : false
  const runtime = useQuery({ ...manager.runtime, refetchInterval: pollInterval })
  const system = useQuery({
    ...manager.system,
    enabled: page === 'overview' || page === 'settings',
    refetchInterval: pollInterval,
  })
  const links = useQuery({
    ...manager.links,
    enabled: page === 'overview',
    refetchInterval: pollInterval,
  })
  const logs = useQuery({
    ...manager.logs,
    enabled: page === 'comfyui',
    refetchInterval: pollInterval,
  })
  const lifecycle = useMutation({
    mutationFn: manager.runAction,
    onSuccess: (_, action) => {
      toast.success(t(`runtime.${action}.sent`))
    },
    onError: (error) => {
      toast.error(runtimeError(error))
      void runtime.refetch()
    },
  })
  const runtimeProps = { status: runtime.data, pending: lifecycle.isPending, run: lifecycle.mutate }

  useEffect(() => {
    applyTheme(theme)
  }, [theme])
  useEffect(signalMounted, [])

  return (
    <>
      <a href="#main-content" className="skip-link">
        {t('app.skip')}
      </a>
      <Header page={page} onNavigate={setPage} runtime={runtimeProps} />
      <main
        id="main-content"
        tabIndex={-1}
        className="mx-auto flex w-full max-w-5xl flex-col gap-10 px-5 py-10 sm:px-8 sm:py-14"
      >
        {status === 'reconnecting' && (
          <Alert role="status">
            <AlertDescription>{t('app.reconnecting')}</AlertDescription>
          </Alert>
        )}
        <h1 className="text-headline">{t(`page.${page}`)}</h1>
        {page === 'overview' && (
          <>
            <div className="grid min-w-0 items-start gap-6 lg:grid-cols-[minmax(0,7fr)_minmax(0,5fr)]">
              <Section title={t('system.title')}>
                <LoadState query={system} section={t('system.title')}>
                  {(data) => <SystemDetails system={data} authEnabled={authEnabled} />}
                </LoadState>
              </Section>
              <Section title={t('storage.title')}>
                <LoadState query={system} section={t('storage.title')}>
                  {({ disks }) => <StorageDetails disks={disks} />}
                </LoadState>
              </Section>
            </div>
            <Section title={t('services.title')}>
              <LoadState query={links} section={t('services.title')}>
                {(data) => <ServiceLinks links={data} />}
              </LoadState>
            </Section>
          </>
        )}
        {page === 'comfyui' && (
          <>
            <Section title={t('runtime.title')}>
              <LoadState query={runtime} section={t('runtime.title')}>
                {(data) => (
                  <>
                    <RuntimeControls {...runtimeProps} />
                    <RuntimeDetail status={data} />
                  </>
                )}
              </LoadState>
            </Section>
            <LogViewer
              loading={logs.isPending}
              failed={logs.isError}
              retry={() => void logs.refetch()}
            />
          </>
        )}
        {page === 'settings' && (
          <>
            <Section title={t('settings.appearance')}>
              <Appearance />
            </Section>
            <Section title={t('settings.about')}>
              <LoadState query={system} section={t('settings.about')}>
                {({ versions }) => <About versions={versions} />}
              </LoadState>
            </Section>
          </>
        )}
        {(page === 'models' || page === 'nodes' || page === 'outputs') && (
          <Empty>{t('app.placeholder')}</Empty>
        )}
      </main>
      <Toaster label={t('app.notifications')} />
    </>
  )
}
