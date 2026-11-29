import { queryOptions, type QueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'

import { jobResult, MAX_NODE_LOG_LINES } from '@/features/nodes/node-model'
import type { NodeItem } from '@/shared/api/contracts/NodeItem'
import type { NodeItemSummary } from '@/shared/api/contracts/NodeItemSummary'
import type { NodeJob } from '@/shared/api/contracts/NodeJob'
import type { NodeJobSummary } from '@/shared/api/contracts/NodeJobSummary'
import type { WsFrame } from '@/shared/api/contracts/WsFrame'
import { createNodeJob, getNodeJob, listNodeJobs } from '@/shared/api/nodes'

export type NodeFrame = Extract<WsFrame, { type: 'node.job' | 'node.item' | 'node.log' }>

function patchItem<J extends NodeJobSummary>(
  job: J,
  index: number,
  change: (item: NodeItemSummary) => NodeItemSummary,
): J {
  if (!job.results.some((item) => item.index === index)) return job
  return {
    ...job,
    results: job.results.map((item) => (item.index === index ? change(item) : item)),
  }
}

/**
 * Applies one frame to a job summary or a full job: `node.job` replaces the job fields,
 * `node.item` the item fields, and `node.log` appends to the item's log (full jobs only,
 * newest `MAX_NODE_LOG_LINES` kept). Frames for other jobs and unknown items change nothing.
 */
export function applyNodeFrame<J extends NodeJobSummary>(job: J, frame: NodeFrame): J {
  if (job.job_id !== frame.data.job_id) return job
  switch (frame.type) {
    case 'node.job': {
      const { status, message, restarted } = frame.data
      return { ...job, status, message, restarted }
    }
    case 'node.item': {
      const { index, url, repository, status, dependency_method, message } = frame.data
      return patchItem(job, index, (item) => ({
        ...item,
        url,
        repository,
        status,
        dependency_method,
        message,
      }))
    }
    case 'node.log': {
      const { index, line } = frame.data
      return patchItem(job, index, (item) =>
        'logs' in item
          ? { ...item, logs: [...(item as NodeItem).logs, line].slice(-MAX_NODE_LOG_LINES) }
          : item,
      )
    }
  }
}

export function summarizeNodeJob(job: NodeJob): NodeJobSummary {
  return {
    ...job,
    results: job.results.map(
      ({ index, url, repository, status, dependency_method, message }): NodeItemSummary => ({
        index,
        url,
        repository,
        status,
        dependency_method,
        message,
      }),
    ),
  }
}

export function createNodeState(client: QueryClient) {
  // Jobs this browser submitted: only their result is announced with a toast.
  const submitted = new Set<string>()
  // Frames received while a snapshot request is in flight, replayed over that snapshot.
  const inflight = new Set<NodeFrame[]>()

  async function withReplay<T>(
    load: () => Promise<T>,
    replay: (snapshot: T, frames: NodeFrame[]) => T,
  ): Promise<T> {
    const frames: NodeFrame[] = []
    inflight.add(frames)
    try {
      return replay(await load(), frames)
    } finally {
      inflight.delete(frames)
    }
  }

  const nodeJobs = queryOptions({
    queryKey: ['nodes', 'jobs'],
    staleTime: Infinity,
    queryFn: ({ signal }) =>
      withReplay(
        () => listNodeJobs(signal),
        (jobs, frames) =>
          frames.reduce((current, frame) => current.map((job) => applyNodeFrame(job, frame)), jobs),
      ),
  })
  const nodeJob = (id: string) =>
    queryOptions({
      queryKey: ['nodes', 'job', id],
      staleTime: Infinity,
      queryFn: ({ signal }) =>
        withReplay(
          () => getNodeJob(id, signal),
          (job, frames) => frames.reduce((current, frame) => applyNodeFrame(current, frame), job),
        ),
    })

  function onNodeFrame(frame: NodeFrame) {
    const id = frame.data.job_id
    const known = client.getQueryData(nodeJobs.queryKey)
    // Log lines are never replayed: a line already in the snapshot would show twice.
    if (frame.type !== 'node.log') {
      for (const frames of inflight) frames.push(frame)
      client.setQueryData(
        nodeJobs.queryKey,
        (jobs) => jobs && jobs.map((job) => applyNodeFrame(job, frame)),
      )
    }
    client.setQueryData(nodeJob(id).queryKey, (job) => job && applyNodeFrame(job, frame))
    if (known && !known.some((job) => job.job_id === id)) {
      void client.invalidateQueries({ queryKey: nodeJobs.queryKey })
    }
    if (frame.type === 'node.job' && submitted.has(id)) {
      const result = jobResult(frame.data.status, frame.data.restarted)
      if (result) {
        submitted.delete(id)
        toast[result.level](result.title, { description: result.description })
      }
    }
  }

  async function submitNodeJob(urls: string[]): Promise<NodeJob> {
    const job = await createNodeJob(urls)
    submitted.add(job.job_id)
    client.setQueryData(nodeJob(job.job_id).queryKey, job)
    client.setQueryData(
      nodeJobs.queryKey,
      (jobs) =>
        jobs && [summarizeNodeJob(job), ...jobs.filter((entry) => entry.job_id !== job.job_id)],
    )
    // Frames sent before this response may be missing from the entries above.
    void client.invalidateQueries({ queryKey: ['nodes'] })
    return job
  }

  return { nodeJobs, nodeJob, onNodeFrame, submitNodeJob }
}
