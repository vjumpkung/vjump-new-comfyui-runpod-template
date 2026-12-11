import { AlertTriangle, Copy, ExternalLink } from 'lucide-react'
import { useRef, useState } from 'react'
import { toast } from 'sonner'

import type { DiskInfo } from '@/shared/api/contracts/DiskInfo'
import type { ServiceLink } from '@/shared/api/contracts/ServiceLink'
import type { SystemInfo } from '@/shared/api/contracts/SystemInfo'
import { t } from '@/shared/i18n/t'
import { copyText } from '@/shared/lib/clipboard'
import { formatBytes } from '@/shared/lib/format'
import { Alert, AlertDescription } from '@/shared/ui/alert'
import { Button, buttonVariants } from '@/shared/ui/button'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogTitle,
} from '@/shared/ui/dialog'
import { Empty } from '@/shared/ui/empty'

import { serviceUrl } from './service-url'

function Meter({
  label,
  name = label,
  text,
  value,
  max = 100,
}: {
  label: string
  name?: string
  text: string
  value: number
  max?: number
}) {
  return (
    <div className="min-w-0">
      <div className="flex flex-wrap justify-between gap-2 text-label">
        <span>{label}</span>
        <span className="tabular">{text}</span>
      </div>
      <progress
        className="vram-progress mt-2 block h-2 w-full"
        max={Math.max(1, max)}
        value={value}
        aria-label={name}
      />
    </div>
  )
}

export function SystemDetails({
  system,
  authEnabled,
}: {
  system: SystemInfo
  authEnabled?: boolean
}) {
  const { gpus, torch, cpu_percent: cpu, memory } = system
  const pending = torch.state === 'pending'
  const torchStatus = t(
    torch.state === 'failed' ? 'system.failed' : pending ? 'system.pending' : 'common.unavailable',
  )
  const cuda = torch.cuda_available
  const noCuda = cuda === false || (cuda === undefined && system.gpu_reason === 'no_gpu')

  return (
    <div className="grid gap-5">
      {noCuda && (
        <Alert>
          <AlertTriangle aria-hidden="true" />
          <AlertDescription>{t('system.noCuda')}</AlertDescription>
        </Alert>
      )}
      {system.platform === 'vast' && authEnabled === false && (
        <Alert>
          <AlertTriangle aria-hidden="true" />
          <AlertDescription>{t('system.publicVast')}</AlertDescription>
        </Alert>
      )}
      <dl className="grid gap-4 sm:grid-cols-2">
        {[
          [t('system.platform'), t(`system.platform.${system.platform}`)],
          ...(system.pod_id ? [[t('system.pod'), system.pod_id]] : []),
          [t('system.cudaDriver'), system.cuda_driver ?? t('common.unavailable')],
          [t('system.cuda'), torch.cuda_version ?? torchStatus],
          [t('system.torch'), torch.torch_version ?? torchStatus],
          [
            t('system.cudaAvailable'),
            cuda === undefined ? torchStatus : t(cuda ? 'system.yes' : 'system.no'),
          ],
        ].map(([label, value]) => (
          <div key={label} className="min-w-0">
            <dt className="text-label text-muted-foreground">{label}</dt>
            <dd className="text-body-ui tabular wrap-anywhere">{value}</dd>
          </div>
        ))}
      </dl>
      {(cpu !== undefined || memory !== undefined) && (
        <div className="grid gap-4 sm:grid-cols-2">
          {cpu !== undefined && <Meter label={t('system.cpu')} text={`${cpu}%`} value={cpu} />}
          {memory !== undefined && (
            <Meter
              label={t('system.ram')}
              text={`${formatBytes(memory.used)} / ${formatBytes(memory.total)}`}
              value={memory.used}
              max={memory.total}
            />
          )}
        </div>
      )}
      {gpus.length === 0 ? (
        <Empty>{t('system.noGpu')}</Empty>
      ) : (
        <ul className="grid min-w-0 gap-4">
          {gpus.map((gpu) => (
            <li className="min-w-0 border-t pt-4" key={gpu.index}>
              <h3 className="text-row-title wrap-anywhere">{gpu.name}</h3>
              <div className="mt-1 text-label text-muted-foreground tabular">
                {t('system.driver')} {gpu.driver}
              </div>
              <div className="mt-3 grid gap-3">
                {gpu.utilization !== undefined && (
                  <Meter
                    label={t('system.gpu')}
                    name={`${gpu.name} ${t('system.gpu')}`}
                    text={`${gpu.utilization}%`}
                    value={gpu.utilization}
                  />
                )}
                <Meter
                  label={t('system.vram')}
                  name={`${gpu.name} ${t('system.vram')}`}
                  text={`${formatBytes(gpu.vram_used)} / ${formatBytes(gpu.vram_total)}`}
                  value={gpu.vram_used}
                  max={gpu.vram_total}
                />
              </div>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

export function StorageDetails({ disks }: { disks: DiskInfo[] }) {
  if (disks.length === 0) return <Empty>{t('app.empty')}</Empty>

  return (
    <dl className="grid gap-4">
      {disks.map(({ mount, free, total }) => (
        <div key={mount} className="min-w-0">
          <dt className="text-row-title">{t(mount === '/' ? 'storage.root' : 'storage.volume')}</dt>
          <dd className="text-body-ui text-muted-foreground tabular">
            {t('storage.free', { free: formatBytes(free), total: formatBytes(total) })}
          </dd>
          <dd className="font-mono text-code-block wrap-anywhere text-muted-foreground">{mount}</dd>
        </div>
      ))}
    </dl>
  )
}

export function ServiceLinks({ links }: { links: ServiceLink[] }) {
  const [manualCopy, setManualCopy] = useState<string>()
  const returnFocus = useRef<HTMLButtonElement | null>(null)
  const targets = links.flatMap((link, index) => {
    const href = serviceUrl(link, window.location.href)
    if (!href) return []
    const name =
      link.service === 'tunnel'
        ? t('services.tunnel', { port: link.port })
        : t(`services.${link.service}`)
    return [{ href, name, port: link.port, service: link.service, index }]
  })

  async function copy(href: string, trigger: HTMLButtonElement) {
    if (await copyText(href)) {
      toast.success(t('services.copied'))
    } else {
      returnFocus.current = trigger
      setManualCopy(href)
    }
  }

  if (targets.length === 0) return <Empty>{t('services.empty')}</Empty>

  return (
    <>
      <ul className="flex flex-wrap gap-3">
        {targets.map(({ name, href, port, service, index }) => (
          <li key={`${service}-${port}-${index}`} className="flex max-w-full items-center gap-1.5">
            <a
              className={buttonVariants({ variant: 'outline' })}
              href={href}
              target="_blank"
              rel="noopener"
            >
              {name}
              <ExternalLink data-icon="inline-end" aria-hidden="true" />
            </a>
            <Button
              variant="outline"
              size="icon"
              aria-label={t('services.copy', { service: name })}
              onClick={(event) => void copy(href, event.currentTarget)}
            >
              <Copy aria-hidden="true" />
            </Button>
          </li>
        ))}
      </ul>
      <Dialog
        open={manualCopy !== undefined}
        onOpenChange={(open) => {
          if (!open) setManualCopy(undefined)
        }}
      >
        <DialogContent showCloseButton={false} finalFocus={returnFocus}>
          <DialogTitle>{t('services.copyManually')}</DialogTitle>
          <DialogDescription>{t('services.select')}</DialogDescription>
          <textarea
            readOnly
            value={manualCopy ?? ''}
            aria-label={t('services.copyManually')}
            onFocus={(event) => event.currentTarget.select()}
            className="min-h-24 w-full rounded-lg border border-input bg-card p-3 font-mono text-code-block"
          />
          <DialogFooter>
            <DialogClose render={<Button variant="outline" />}>{t('common.close')}</DialogClose>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  )
}
