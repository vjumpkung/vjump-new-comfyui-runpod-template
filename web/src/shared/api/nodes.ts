import type { CreateNodeJobRequest } from './contracts/CreateNodeJobRequest'
import type { InstalledNode } from './contracts/InstalledNode'
import type { NodeJob } from './contracts/NodeJob'
import type { NodeJobSummary } from './contracts/NodeJobSummary'
import { request } from './http'

const nodes = '/api/v1/nodes'
const jobs = `${nodes}/jobs`

export type InstalledAction = 'enable' | 'disable' | 'update' | 'uninstall'

export function listInstalledNodes(signal: AbortSignal) {
  return request<InstalledNode[]>(nodes, { signal })
}

export async function changeInstalledNode(name: string, action: InstalledAction): Promise<void> {
  const path = `${nodes}/${encodeURIComponent(name)}`
  if (action === 'uninstall') await request<void>(path, { method: 'DELETE' })
  else await request<InstalledNode>(`${path}/${action}`, { method: 'POST' })
}

/** `GET /api/v1/nodes/jobs`: install jobs, newest first, without item logs. */
export const listNodeJobs = (signal?: AbortSignal) => request<NodeJobSummary[]>(jobs, { signal })

/** `GET /api/v1/nodes/jobs/{id}`: one job with every item's log. */
export const getNodeJob = (id: string, signal?: AbortSignal) =>
  request<NodeJob>(`${jobs}/${encodeURIComponent(id)}`, { signal })

/** `POST /api/v1/nodes/jobs`: queues an install job (202). */
export const createNodeJob = (urls: string[]) =>
  request<NodeJob>(jobs, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ urls } satisfies CreateNodeJobRequest),
  })
