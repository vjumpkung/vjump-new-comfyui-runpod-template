import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { toast } from 'sonner'

import type { InstalledNode } from '@/shared/api/contracts/InstalledNode'
import { ApiError } from '@/shared/api/http'
import { changeInstalledNode, type InstalledAction } from '@/shared/api/nodes'
import { t } from '@/shared/i18n/t'
import { Alert, AlertDescription } from '@/shared/ui/alert'
import { Badge } from '@/shared/ui/badge'
import { Button } from '@/shared/ui/button'
import { ConfirmAction } from '@/shared/ui/confirm-action'
import { Empty } from '@/shared/ui/empty'

type NodeChange = { name: string; action: InstalledAction }

export function InstalledNodes({
  nodes,
  restart,
  canRestart,
}: {
  nodes: InstalledNode[]
  restart: () => Promise<void>
  canRestart: boolean
}) {
  const [uninstall, setUninstall] = useState<string>()
  const [restartNeeded, setRestartNeeded] = useState(false)
  const [confirmRestart, setConfirmRestart] = useState(false)
  const queryClient = useQueryClient()
  const change = useMutation({
    mutationFn: ({ name, action }: NodeChange) => changeInstalledNode(name, action),
    onSuccess: async () => {
      setUninstall(undefined)
      setRestartNeeded(true)
      await queryClient.invalidateQueries({ queryKey: ['installed-nodes'] })
      toast.success(t('nodes.installed.saved'))
    },
    onError: (error) =>
      toast.error(
        t(
          error instanceof ApiError && error.code === 'busy'
            ? 'error.busy'
            : error instanceof ApiError && error.status === 409
              ? 'nodes.installed.conflict'
              : 'error.generic',
        ),
      ),
  })
  const restarting = useMutation({
    mutationFn: restart,
    onSuccess: () => setRestartNeeded(false),
    onSettled: () => setConfirmRestart(false),
  })

  return (
    <>
      {restartNeeded && (
        <Alert>
          <AlertDescription className="flex flex-wrap items-center gap-3">
            {t('customNodes.restartHint')}
            <Button
              variant="outline"
              disabled={!canRestart || change.isPending || restarting.isPending}
              onClick={() => setConfirmRestart(true)}
            >
              {t('customNodes.restartComfy')}
            </Button>
          </AlertDescription>
        </Alert>
      )}
      {nodes.length === 0 ? (
        <Empty>{t('nodes.installed.empty')}</Empty>
      ) : (
        <ul className="divide-y">
          {nodes.map(({ name, enabled, branch, commit, dirty, remote }) => (
            <li key={name} className="flex flex-wrap items-center justify-between gap-3 py-3">
              <div className="grid min-w-0 gap-1">
                <div className="flex flex-wrap items-center gap-2">
                  <h3 className="text-row-title wrap-anywhere">{name}</h3>
                  <Badge variant={enabled ? 'secondary' : 'outline'}>
                    {t(enabled ? 'common.enabled' : 'common.disabled')}
                  </Badge>
                  {dirty && <Badge variant="outline">{t('nodes.installed.dirty')}</Badge>}
                </div>
                {commit && (
                  <p className="text-label text-muted-foreground">
                    <span className="sr-only">{t('customNodes.commit')} </span>
                    <code title={commit}>{commit.slice(0, 12)}</code>
                    {branch && ` · ${branch}`}
                  </p>
                )}
              </div>
              <div className="flex flex-wrap gap-1">
                <Button
                  variant="outline"
                  disabled={change.isPending}
                  aria-label={t(
                    enabled ? 'nodes.installed.disableNamed' : 'nodes.installed.enableNamed',
                    { name },
                  )}
                  onClick={() => change.mutate({ name, action: enabled ? 'disable' : 'enable' })}
                >
                  {t(enabled ? 'common.disable' : 'common.enable')}
                </Button>
                <Button
                  variant="outline"
                  disabled={change.isPending || dirty || !remote}
                  aria-label={t('nodes.installed.updateNamed', { name })}
                  onClick={() => change.mutate({ name, action: 'update' })}
                >
                  {t('common.update')}
                </Button>
                <Button
                  variant="ghost"
                  disabled={change.isPending}
                  aria-label={t('nodes.installed.uninstallNamed', { name })}
                  onClick={() => setUninstall(name)}
                >
                  {t('common.uninstall')}
                </Button>
              </div>
            </li>
          ))}
        </ul>
      )}
      <ConfirmAction
        open={uninstall !== undefined}
        title={t('customNodes.confirm.uninstallTitle', { name: uninstall ?? '' })}
        description={t('nodes.installed.uninstallPermanent')}
        confirmLabel={t('common.uninstall')}
        cancelLabel={t('common.cancel')}
        pending={change.isPending}
        close={() => setUninstall(undefined)}
        confirm={() => {
          if (uninstall) change.mutate({ name: uninstall, action: 'uninstall' })
        }}
      />
      <ConfirmAction
        open={confirmRestart}
        title={t('runtime.restart.confirm')}
        description={t('runtime.restart.description')}
        confirmLabel={t('runtime.restart')}
        cancelLabel={t('common.cancel')}
        pending={restarting.isPending}
        destructive={false}
        close={() => setConfirmRestart(false)}
        confirm={() => restarting.mutate()}
      />
    </>
  )
}
