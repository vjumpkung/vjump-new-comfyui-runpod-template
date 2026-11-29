import { create } from 'zustand'

import type { TokenRequired } from '@/shared/api/contracts/TokenRequired'

export type TokenDemand = Pick<TokenRequired, 'provider' | 'reason'>
export type TokenRetry = { key: string; run: () => Promise<unknown> }
export type TokenPrompt = TokenDemand & { retries: TokenRetry[] }

export function enqueueTokenPrompt(
  prompts: TokenPrompt[],
  demand: TokenDemand,
  retry?: TokenRetry,
): TokenPrompt[] {
  const current = prompts.find(({ provider }) => provider === demand.provider)
  if (!current) return [...prompts, { ...demand, retries: retry ? [retry] : [] }]
  const retries =
    !retry || current.retries.some(({ key }) => key === retry.key)
      ? current.retries
      : [...current.retries, retry]
  return prompts.map((prompt) =>
    prompt === current
      ? { ...prompt, reason: demand.reason === 'rejected' ? 'rejected' : prompt.reason, retries }
      : prompt,
  )
}

export const useTokenPrompts = create<{
  prompts: TokenPrompt[]
  enqueue: (demand: TokenDemand, retry?: TokenRetry) => void
  dismiss: (provider: TokenDemand['provider']) => TokenRetry[]
}>()((set, get) => ({
  prompts: [],
  enqueue: (demand, retry) =>
    set(({ prompts }) => ({ prompts: enqueueTokenPrompt(prompts, demand, retry) })),
  dismiss: (provider) => {
    const { prompts } = get()
    set({ prompts: prompts.filter((prompt) => prompt.provider !== provider) })
    return prompts.find((prompt) => prompt.provider === provider)?.retries ?? []
  },
}))
