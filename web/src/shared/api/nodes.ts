import type { CreateNodeJobRequest } from './contracts/CreateNodeJobRequest'
import type { NodeJob } from './contracts/NodeJob'
import type { NodeJobSummary } from './contracts/NodeJobSummary'
import { request } from './http'

const jobs = '/api/v1/nodes/jobs'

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
