import { queryOptions, type QueryClient } from '@tanstack/react-query'

import type { DownloadJob } from '@/shared/api/contracts/DownloadJob'
import type { WsFrame } from '@/shared/api/contracts/WsFrame'
import { getSettings } from '@/shared/api/credentials'
import {
  getCatalog,
  getCategories,
  getDownloads,
  getPackPreview,
  refreshCatalog,
  requestDownloadAction,
  type DownloadAction,
} from '@/shared/api/models'

type DownloadFrame = Extract<
  WsFrame,
  { type: 'download.updated' | 'download.progress' | 'download.removed' }
>

export function applyDownloadFrame(jobs: DownloadJob[], frame: DownloadFrame): DownloadJob[] {
  const { data } = frame
  const index = jobs.findIndex((job) => job.id === data.id)
  switch (frame.type) {
    case 'download.updated':
      return index === -1
        ? [frame.data, ...jobs].sort((a, b) => b.created_ms - a.created_ms)
        : jobs.map((job, i) => (i === index ? frame.data : job))
    case 'download.progress': {
      if (index === -1 || jobs[index].state !== 'downloading') return jobs
      const { bytes_done, bytes_total, speed_bps, eta_s, estimated } = frame.data
      return jobs.map((job, i) =>
        i === index ? { ...job, bytes_done, bytes_total, speed_bps, eta_s, estimated } : job,
      )
    }
    case 'download.removed':
      return index === -1 ? jobs : jobs.filter((job) => job.id !== data.id)
  }
}

export function createDownloadState(client: QueryClient) {
  let downloadEvents: DownloadFrame[] | undefined
  const downloads = queryOptions({
    queryKey: ['downloads'],
    staleTime: Infinity,
    queryFn: async ({ signal }) => {
      const updates: DownloadFrame[] = []
      downloadEvents = updates
      try {
        const snapshot = await getDownloads(signal)
        return updates.reduce(applyDownloadFrame, snapshot)
      } finally {
        if (downloadEvents === updates) downloadEvents = undefined
      }
    },
  })
  const catalog = queryOptions({
    queryKey: ['catalog'],
    staleTime: Infinity,
    queryFn: ({ signal }) => getCatalog(signal),
  })
  const categories = queryOptions({
    queryKey: ['categories'],
    staleTime: Infinity,
    queryFn: ({ signal }) => getCategories(signal),
  })
  const settings = queryOptions({
    queryKey: ['settings'],
    staleTime: Infinity,
    queryFn: ({ signal }) => getSettings(signal),
  })
  const packPreview = (id: string) =>
    queryOptions({
      queryKey: [...catalog.queryKey, 'pack', id],
      staleTime: 600_000,
      queryFn: ({ signal }) => getPackPreview(id, signal),
    })

  function onDownloadFrame(frame: DownloadFrame) {
    downloadEvents?.push(frame)
    client.setQueryData(downloads.queryKey, (jobs) => jobs && applyDownloadFrame(jobs, frame))
  }

  function reloadDownloads() {
    return client.invalidateQueries({ queryKey: downloads.queryKey })
  }

  function reloadSettings() {
    return client.invalidateQueries({ queryKey: settings.queryKey })
  }

  function reloadCatalog() {
    return client.invalidateQueries({ queryKey: catalog.queryKey })
  }

  async function refreshPacks() {
    await refreshCatalog()
    await reloadCatalog()
  }

  async function runDownloadAction(id: string, action: DownloadAction) {
    try {
      await requestDownloadAction(id, action)
    } finally {
      void reloadDownloads()
    }
  }

  return {
    downloads,
    catalog,
    categories,
    settings,
    packPreview,
    onDownloadFrame,
    reloadDownloads,
    reloadSettings,
    reloadCatalog,
    refreshPacks,
    runDownloadAction,
  }
}
