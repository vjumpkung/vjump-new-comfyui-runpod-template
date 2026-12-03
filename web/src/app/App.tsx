import { useMutation, useQuery } from '@tanstack/react-query'
import { useEffect, useRef, useState } from 'react'
import { toast } from 'sonner'

import { ConflictDialog } from '@/features/models/conflict-dialog'
import { downloadUrl, providerForUrl } from '@/features/models/model-input'
import { conflictChoices, tokenRequired } from '@/features/models/submission-errors'
import { TokenDialog } from '@/features/models/token-dialog'
import { useTokenPrompts } from '@/features/models/token-prompts'
import { comfyOpenUrl } from '@/features/overview/service-url'
import { ServiceLinks, StorageDetails, SystemDetails } from '@/features/overview/system-panels'
import { LogViewer } from '@/features/runtime/log-viewer'
import { RuntimeControls, RuntimeDetail } from '@/features/runtime/runtime-controls'
import { canRun, runtimeError } from '@/features/runtime/runtime-model'
import { Credentials } from '@/features/settings/credentials'
import { About, Access, Appearance, Bandwidth, Language } from '@/features/settings/settings-panels'
import type { ConflictPolicy } from '@/shared/api/contracts/ConflictPolicy'
import type { DownloadRequest } from '@/shared/api/contracts/DownloadRequest'
import { ApiError } from '@/shared/api/http'
import { createDownload } from '@/shared/api/models'
import { useLocale } from '@/shared/i18n/locale'
import { t } from '@/shared/i18n/t'
import { useHashPage } from '@/shared/lib/hash-page'
import { applyTheme, useResolvedTheme } from '@/shared/lib/theme'
import { Alert, AlertDescription } from '@/shared/ui/alert'
import { Section } from '@/shared/ui/section'
import { Toaster } from '@/shared/ui/sonner'

import { useConnection, type ManagerState } from './manager-state'
import { ModelsPage } from './models-page'
import { NodesPage } from './nodes-page'
import { OutputsPage } from './outputs-page'
import { revealQueue } from './reveal-queue'
import { Header, pageLabel } from './shell/header'
import { LoadState } from './shell/load-state'
import { ScrollToTop } from './shell/scroll-to-top'

/** Tells the plain DOM boot script and its loading state that the app is running. */
function signalMounted() {
  document.documentElement.dataset.appMounted = 'true'
  window.dispatchEvent(new Event('app:mounted'))
}

export function App({ manager }: { manager: ManagerState }) {
  // Refresh translated labels without remounting the current page or losing focus.
  useLocale((state) => state.locale)
  const page = useHashPage()
  const [conflict, setConflict] = useState<{
    request: DownloadRequest
    choices: ConflictPolicy[]
  }>()
  const submitRef = useRef<HTMLButtonElement>(null)
  const headingRef = useRef<HTMLHeadingElement>(null)
  const theme = useResolvedTheme()
  const { status, authEnabled } = useConnection()
  const pollInterval = status === 'reconnecting' ? 5_000 : false
  const runtime = useQuery({ ...manager.runtime, refetchInterval: pollInterval })
  const system = useQuery({
    ...manager.system,
    refetchInterval: pollInterval,
  })
  const links = useQuery({
    ...manager.links,
    refetchInterval: pollInterval,
  })
  const logs = useQuery({
    ...manager.logs,
    enabled: page === 'comfyui',
    refetchInterval: pollInterval,
  })
  const settings = useQuery({
    ...manager.settings,
    enabled: page === 'settings',
    refetchInterval: pollInterval,
  })
  const download = useMutation({ mutationFn: submitDownload })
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
  const comfyHref =
    runtime.data?.state === 'running' && !lifecycle.isPending && system.data && links.data
      ? comfyOpenUrl(links.data, system.data.platform, window.location.href)
      : undefined
  const systemLoading = system.isPending && !system.isFetched
  const disks = system.data?.disks
  const volume = disks?.find(({ mount }) => mount !== '/') ?? disks?.[0]

  async function submitDownload(request: DownloadRequest): Promise<void> {
    try {
      const { result } = await createDownload(request)
      toast.success(result)
      revealQueue()
      void manager.reloadDownloads()
    } catch (error) {
      const choices = conflictChoices(error)
      const url = downloadUrl(request.url)
      const demand = tokenRequired(error, url && providerForUrl(url))
      if (choices) {
        setConflict({ request, choices })
      } else if (demand) {
        const { job_id: id, ...prompt } = demand
        useTokenPrompts.getState().enqueue(prompt, {
          key: id ?? 'custom-url',
          run: () => (id ? manager.runDownloadAction(id, 'retry') : submitDownload(request)),
        })
        void manager.reloadDownloads()
      } else {
        toast.error(
          error instanceof ApiError && error.code === 'invalid'
            ? t('models.custom.invalidRequest')
            : t('error.generic'),
        )
      }
    }
  }

  useEffect(() => {
    applyTheme(theme)
  }, [theme])
  useEffect(signalMounted, [])

  return (
    <>
      <a
        href="#main-content"
        className="skip-link"
        onClick={(event) => {
          event.preventDefault()
          document.getElementById('main-content')?.focus()
        }}
      >
        {t('app.skip')}
      </a>
      <Header page={page} runtime={runtimeProps} comfyHref={comfyHref} />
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
        <h1 ref={headingRef} tabIndex={-1} className="text-headline">
          {t(pageLabel[page])}
        </h1>
        {page === 'overview' && (
          <>
            <div className="grid min-w-0 items-start gap-6 lg:grid-cols-[minmax(0,7fr)_minmax(0,5fr)]">
              <Section title={t('system.title')}>
                <LoadState query={system} section={t('system.title')}>
                  {(data) => <SystemDetails system={data} authEnabled={authEnabled} />}
                </LoadState>
              </Section>
              {!systemLoading && (
                <Section title={t('storage.title')}>
                  <LoadState query={system} section={t('storage.title')}>
                    {({ disks }) => <StorageDetails disks={disks} />}
                  </LoadState>
                </Section>
              )}
            </div>
            {!systemLoading && (
              <Section title={t('services.title')}>
                <LoadState query={links} section={t('services.title')}>
                  {(data) => <ServiceLinks links={data} />}
                </LoadState>
              </Section>
            )}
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
            <Section title={t('settings.credentials')}>
              <LoadState query={settings} section={t('settings.credentials')}>
                {({ credentials }) => (
                  <Credentials presence={credentials} reload={manager.reloadSettings} />
                )}
              </LoadState>
            </Section>
            <Section title={t('settings.appearance')}>
              <Appearance />
            </Section>
            <Section title={t('settings.language')}>
              <Language />
            </Section>
            <Section title={t('settings.access')}>
              <LoadState query={settings} section={t('settings.access')}>
                {({ auth_enabled }) => <Access enabled={auth_enabled} />}
              </LoadState>
            </Section>
            <Section title={t('settings.bandwidth')}>
              <LoadState query={settings} section={t('settings.bandwidth')}>
                {(data) => (
                  <Bandwidth
                    limit={data.bandwidth_limit_bps ?? 0}
                    reload={manager.reloadSettings}
                  />
                )}
              </LoadState>
            </Section>
            <Section title={t('settings.about')}>
              <LoadState query={system} section={t('settings.about')}>
                {({ versions }) => <About versions={versions} />}
              </LoadState>
            </Section>
          </>
        )}
        {page === 'models' && (
          <ModelsPage
            manager={manager}
            pollInterval={pollInterval}
            submit={download.mutate}
            pending={download.isPending}
            submitRef={submitRef}
            free={volume?.free}
          />
        )}
        {page === 'nodes' && (
          <NodesPage
            manager={manager}
            pollInterval={pollInterval}
            restart={() => lifecycle.mutateAsync('restart')}
            canRestart={!lifecycle.isPending && canRun(runtime.data?.state, 'restart')}
          />
        )}
        {page === 'outputs' && <OutputsPage />}
      </main>
      <ScrollToTop headingRef={headingRef} />
      <ConflictDialog
        choices={conflict?.choices}
        choose={(on_conflict) => {
          if (!conflict) return
          setConflict(undefined)
          download.mutate({ ...conflict.request, on_conflict })
        }}
        dismiss={() => setConflict(undefined)}
        finalFocus={submitRef}
      />
      <TokenDialog reloadSettings={manager.reloadSettings} suspended={Boolean(conflict)} />
      <Toaster label={t('app.notifications')} />
    </>
  )
}
