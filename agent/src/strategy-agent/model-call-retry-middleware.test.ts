import { BaseChatModel } from '@langchain/core/language_models/chat_models'
import {
  AIMessage,
  AIMessageChunk,
  HumanMessage,
} from '@langchain/core/messages'
import type { ChatResult } from '@langchain/core/outputs'
import { createAgent, createMiddleware } from 'langchain'
import { describe, expect, it, vi } from 'vitest'

import { AbortedModelCallError } from '#strategy-agent/aborting-model-call-middleware'
import { createModelCallRetryMiddleware } from '#strategy-agent/model-call-retry-middleware'
import { NonAssistantModelResponseError } from '#strategy-agent/non-assistant-model-response-middleware'

class ScriptedChatModel extends BaseChatModel {
  attempts = 0

  constructor(
    private readonly responses: readonly (Error | AIMessage | AIMessageChunk)[],
  ) {
    super({})
  }

  override bindTools(
    ...args: Parameters<NonNullable<BaseChatModel['bindTools']>>
  ): ReturnType<NonNullable<BaseChatModel['bindTools']>> {
    void args
    return this
  }

  override _llmType(): string {
    return 'scripted'
  }

  override _generate(): Promise<ChatResult> {
    const response = this.responses[this.attempts]
    this.attempts += 1
    if (response instanceof Error) return Promise.reject(response)

    return Promise.resolve({
      generations: [
        { text: 'done', message: response ?? new AIMessage('done') },
      ],
    })
  }
}

const buildAgent = (model: ScriptedChatModel) =>
  createAgent({
    model,
    tools: [],
    middleware: [createModelCallRetryMiddleware()],
  })

const invokeOutcome = (agent: {
  invoke: (input: { messages: HumanMessage[] }) => Promise<unknown>
}) =>
  agent.invoke({ messages: [new HumanMessage('sample request')] }).then(
    () => 'resolved' as const,
    () => 'rejected' as const,
  )

const runAgent = async (model: ScriptedChatModel, invocations = 1) => {
  const agent = buildAgent(model)
  const outcomes: ('resolved' | 'rejected')[] = []

  for (let invocation = 0; invocation < invocations; invocation += 1) {
    outcomes.push(await invokeOutcome(agent))
  }

  return { outcomes, attempts: model.attempts }
}

const runAgentWithFakeTimers = async (
  model: ScriptedChatModel,
  invocations = 1,
) => {
  vi.useFakeTimers()
  try {
    const result = runAgent(model, invocations)
    await vi.runAllTimersAsync()
    return await result
  } finally {
    vi.useRealTimers()
  }
}

describe('createModelCallRetryMiddleware', () => {
  it('retries a call-duration abort once for each model call', async () => {
    const model = new ScriptedChatModel(
      Array.from(
        { length: 4 },
        () => new AbortedModelCallError('duration expired', 'call-duration'),
      ),
    )
    expect(await runAgentWithFakeTimers(model, 2)).toEqual({
      outcomes: ['rejected', 'rejected'],
      attempts: 4,
    })
  })

  it('keeps two retries for other retryable errors', async () => {
    const serverError = Object.assign(new Error('temporary server failure'), {
      status: 503,
    })
    const timeoutError = new Error('temporary timeout')
    timeoutError.name = 'TimeoutError'
    const model = new ScriptedChatModel([serverError, timeoutError])

    expect(await runAgentWithFakeTimers(model)).toEqual({
      outcomes: ['resolved'],
      attempts: 3,
    })
  })

  it('uses a new consumed reservation for each actual retry', async () => {
    const model = new ScriptedChatModel([
      Object.assign(new Error('temporary server failure'), { status: 503 }),
      new AIMessage('done'),
    ])
    const reserved: string[] = []
    const consumed: string[] = []
    const agent = createAgent({
      model,
      tools: [],
      middleware: [
        createModelCallRetryMiddleware(
          (callId) => {
            reserved.push(callId)
            return Promise.resolve()
          },
          (callId, state) => {
            if (state === 'consumed') consumed.push(callId)
            return Promise.resolve()
          },
        ),
      ],
    })

    const outcome = await invokeOutcome(agent)

    const actual = JSON.stringify({
      outcome,
      attempts: model.attempts,
      reservations: reserved.length,
      retryUsesAnotherCallId: new Set(reserved).size === 2,
      eachAttemptWasConsumed:
        consumed.length === 2 &&
        consumed.every((callId) => reserved.includes(callId)),
    })
    expect(actual).toBe(
      '{"outcome":"resolved","attempts":2,"reservations":2,"retryUsesAnotherCallId":true,"eachAttemptWasConsumed":true}',
    )
  })

  it('does not call the model when its reservation request fails', async () => {
    const model = new ScriptedChatModel([new AIMessage('done')])
    let reservationAttempts = 0
    let transitions = 0
    const agent = createAgent({
      model,
      tools: [],
      middleware: [
        createModelCallRetryMiddleware(
          () => {
            reservationAttempts += 1
            return Promise.reject(new TypeError('reservation transport failed'))
          },
          () => {
            transitions += 1
            return Promise.resolve()
          },
        ),
      ],
    })

    const outcome = await invokeOutcome(agent)

    const actual = JSON.stringify({
      outcome,
      attempts: model.attempts,
      reservationAttempts,
      transitions,
    })
    expect(actual).toBe(
      '{"outcome":"rejected","attempts":0,"reservationAttempts":1,"transitions":0}',
    )
  })

  it('does not retry when claiming its reservation fails', async () => {
    const attemptClaim = async () => {
      const model = new ScriptedChatModel([new AIMessage('done')])
      const reserved: string[] = []
      const transitions: Array<{
        callId: string
        state: 'consumed' | 'released'
      }> = []
      const claimError = new Error('reservation claim timed out')
      claimError.name = 'TimeoutError'
      const agent = createAgent({
        model,
        tools: [],
        middleware: [
          createModelCallRetryMiddleware(
            (callId) => {
              reserved.push(callId)
              return Promise.resolve()
            },
            (callId, state) => {
              transitions.push({ callId, state })
              return Promise.reject(claimError)
            },
          ),
        ],
      })

      const outcome = await invokeOutcome(agent)

      return {
        outcome,
        modelAttempts: model.attempts,
        reservations: reserved.length,
        transitions: transitions.map(({ state }) => state),
      }
    }

    expect(await attemptClaim()).toEqual({
      outcome: 'rejected',
      modelAttempts: 0,
      reservations: 1,
      transitions: ['consumed'],
    })
  })

  // random は jitter の位置 (0: 最短、0.5: なし)
  const recordAttemptTimes = async (
    makeError: (elapsedMs: number) => Error | undefined,
    random: number,
  ) => {
    vi.useFakeTimers()
    const randomSpy = vi.spyOn(Math, 'random').mockReturnValue(random)
    try {
      const startedAt = Date.now()
      const attemptedAt: number[] = []
      const agent = createAgent({
        model: new ScriptedChatModel([]),
        tools: [],
        middleware: [
          createModelCallRetryMiddleware(),
          createMiddleware({
            name: 'failingServer',
            wrapModelCall: (request, handler) => {
              const elapsedMs = Date.now() - startedAt
              attemptedAt.push(elapsedMs)
              const error = makeError(elapsedMs)
              return error ? Promise.reject(error) : handler(request)
            },
          }),
        ],
      })

      const result = invokeOutcome(agent)
      await vi.runAllTimersAsync()

      return { outcome: await result, attemptedAt }
    } finally {
      randomSpy.mockRestore()
      vi.useRealTimers()
    }
  }

  it('succeeds by retrying while the server is unreachable for 60 seconds', async () => {
    const actual = await recordAttemptTimes(
      (elapsedMs) =>
        elapsedMs < 60_000 ? new TypeError('terminated') : undefined,
      0,
    )

    expect(actual).toEqual({
      outcome: 'resolved',
      attemptedAt: [0, 22_500, 67_500],
    })
  })

  it.each([
    {
      name: 'a terminated stream',
      makeError: () => new TypeError('terminated'),
      attemptedAt: [0, 30_000, 90_000],
    },
    {
      name: 'an SDK connection error',
      makeError: () => new (class APIConnectionError extends Error {})(),
      attemptedAt: [0, 30_000, 90_000],
    },
    {
      name: 'a connection timeout',
      makeError: () => new DOMException('timed out', 'TimeoutError'),
      attemptedAt: [0, 30_000, 90_000],
    },
    {
      name: 'a 5xx response',
      makeError: () =>
        Object.assign(new Error('server failure'), { status: 503 }),
      attemptedAt: [0, 1_000, 3_000],
    },
    {
      name: 'a statusless SSE error',
      makeError: () =>
        Object.assign(new Error('stream error'), {
          headers: new Headers(),
          error: {},
        }),
      attemptedAt: [0, 1_000, 3_000],
    },
    {
      name: 'a non-assistant response',
      makeError: () => new NonAssistantModelResponseError('generic'),
      attemptedAt: [0, 1_000, 3_000],
    },
    {
      name: 'a call-duration abort',
      makeError: () =>
        new AbortedModelCallError('duration expired', 'call-duration'),
      attemptedAt: [0, 1_000],
    },
  ])('waits before retrying $name', async ({ makeError, attemptedAt }) => {
    expect(await recordAttemptTimes(makeError, 0.5)).toEqual({
      outcome: 'rejected',
      attemptedAt,
    })
  })

  it.each([
    {
      name: 'deadline aborts',
      error: new AbortedModelCallError('deadline elapsed', 'deadline'),
    },
    {
      name: 'phase timeouts',
      error: new AbortedModelCallError(
        'phase timeout elapsed',
        'phase-timeout',
      ),
    },
    {
      name: 'usage limits',
      error: Object.assign(new Error('usage limit reached'), {
        rateLimitType: 'stop',
      }),
    },
  ])('does not retry $name', async ({ error }) => {
    const model = new ScriptedChatModel([error])
    expect(await runAgent(model)).toEqual({
      outcomes: ['rejected'],
      attempts: 1,
    })
  })
})
