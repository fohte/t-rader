import type { Message } from '@a2a-js/sdk'
import { BaseChatModel } from '@langchain/core/language_models/chat_models'
import {
  AIMessage,
  type BaseMessage,
  ChatMessage,
  HumanMessage,
  ToolMessage,
} from '@langchain/core/messages'
import type { ChatResult } from '@langchain/core/outputs'
import { DynamicStructuredTool } from '@langchain/core/tools'
import { convertToOpenAITool } from '@langchain/core/utils/function_calling'
import { ChatOpenAI } from '@langchain/openai'
import { createAgent, createMiddleware } from 'langchain'
import { errAsync, ok, okAsync } from 'neverthrow'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { z } from 'zod'

import { logger } from '#logger'
import type {
  AgentConfig,
  FetchAgentConfig,
} from '#strategy-agent/agent-config-client'
import type {
  BuildPhaseAgentOptions,
  CompiledPhaseAgent,
} from '#strategy-agent/agent-graph/run-agent-graph'
import type { StrategyTaskStep } from '#strategy-agent/agent-graph/step'
import type { ExecutionToolRequest } from '#strategy-agent/execution-tool-client'
import { MAX_MODEL_CALLS_PER_INVOKE } from '#strategy-agent/final-turn-middleware'
import { createReasoningContentAwareFetch } from '#strategy-agent/reasoning-content-middleware'
import type {
  McpToolsClient,
  RunStrategyAgentInput,
  StrategyAgentDeps,
} from '#strategy-agent/strategy-agent'
import {
  createStrategyAgentDeps,
  runStrategyAgent,
} from '#strategy-agent/strategy-agent'
import type {
  FetchSubagentDefinition,
  SubagentDefinition,
} from '#strategy-agent/subagent-definition-client'
import type { TaskExecutionSnapshot } from '#strategy-agent/task-execution-snapshot'
import { MAX_TOOL_CALLS_PER_MODEL_CALL } from '#strategy-agent/tool-call-cap-middleware'
import {
  type CaptureWithFingerprintMock,
  normalizeCaptureWithFingerprintCalls,
} from '#test/capture-with-fingerprint'
import { createFirstOccurrenceLabeler } from '#test/first-occurrence-labeler'
import { normalizeStepTimestamps } from '#test/normalize-step-timestamps'
import {
  type ChatOpenAIFetch,
  createStubChatModel,
} from '#test/stub-chat-model'

const { captureWithFingerprintMock } = vi.hoisted(() => ({
  captureWithFingerprintMock: vi.fn<CaptureWithFingerprintMock>(),
}))

vi.mock('@fohte/service-kit/observability', () => ({
  captureWithFingerprint: captureWithFingerprintMock,
}))

let capturedMcpClientConfig: unknown

vi.mock('@langchain/mcp-adapters', () => ({
  MultiServerMCPClient: vi.fn(function (config: unknown) {
    capturedMcpClientConfig = config
  }),
}))

afterEach(() => vi.unstubAllGlobals())

class FakeChatModel extends BaseChatModel {
  override _llmType(): string {
    return 'fake'
  }

  override _generate(): Promise<ChatResult> {
    return Promise.reject(
      new Error('FakeChatModel should never be invoked directly in tests'),
    )
  }
}

type RateLimitType = 'wait' | 'stop' | 'capacity'

class RateLimitedChatModel extends BaseChatModel {
  constructor(private readonly rateLimitType: RateLimitType) {
    super({})
  }

  override bindTools(
    ...args: Parameters<NonNullable<BaseChatModel['bindTools']>>
  ): ReturnType<NonNullable<BaseChatModel['bindTools']>> {
    void args
    return this
  }

  override _llmType(): string {
    return 'fake'
  }

  override _generate(): Promise<ChatResult> {
    return Promise.reject(
      Object.assign(new Error('rate limited'), {
        rateLimitType: this.rateLimitType,
      }),
    )
  }
}

const buildFakeTool = (name: string): DynamicStructuredTool =>
  new DynamicStructuredTool({
    name,
    description: `fake ${name} tool`,
    schema: z.object({}),
    func: () => Promise.resolve('unused in these tests'),
  })

const buildUserMessage = (text: string): Message => ({
  kind: 'message',
  role: 'user',
  messageId: 'm1',
  parts: [{ kind: 'text', text }],
})

const buildRunInput = (
  overrides: Partial<RunStrategyAgentInput> = {},
): RunStrategyAgentInput => ({
  strategyId: 'strategy-1',
  purpose: undefined,
  taskId: 'task-1',
  strategyTaskId: '22222222-2222-2222-2222-222222222222',
  userMessage: buildUserMessage('do the thing'),
  resumeSteps: undefined,
  asOf: undefined,
  deadlineSignal: undefined,
  ...overrides,
})

// NoopTracer (テスト環境では実 exporter を設定しないため) が返す固定の invalid
// span context。@opentelemetry/api の INVALID_TRACEID/INVALID_SPANID と同じ値。
const NOOP_TRACE_ID = '00000000000000000000000000000000'
const NOOP_SPAN_ID = '0000000000000000'

const UUID_PATTERN =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/

const AGENT_GRAPH = `phases:
  - key: work
    label: Work
    model: example-model-work
    prompt: Complete the task
`

const AGENT_CONFIG: AgentConfig = {
  agentsMd: '# AGENTS',
  skills: { 'ja-stock': 'skill body' },
  agentGraph: AGENT_GRAPH,
  agentSession: 'model: demo-model',
}

interface BuildDepsOptions {
  readonly tools?: readonly DynamicStructuredTool[]
  readonly agentGraph?: string
  readonly taskSnapshot?: TaskExecutionSnapshot
  readonly fetchSubagentDefinition?: FetchSubagentDefinition
  readonly onBuildPhaseAgentOptions?: (options: BuildPhaseAgentOptions) => void
  readonly buildPhaseAgentInvoke?: (
    input: Parameters<CompiledPhaseAgent['invoke']>[0],
    calls: Calls,
    buildOptions: BuildPhaseAgentOptions,
  ) => ReturnType<CompiledPhaseAgent['invoke']>
}

interface McpClientCall {
  readonly executionId: string
  readonly executionToolRequests?: ExecutionToolRequest[]
  readonly subagentExecution?: {
    readonly executionId: string
    readonly definitionKey: string
  }
  closed: boolean
}

interface Calls {
  fetchAgentConfigKey?: Parameters<FetchAgentConfig>[0]
  taskExecutionSnapshotFetchCount: number
  createChatModelCallCount: number
  buildPhaseAgentCallCount: number
  executionToolRequests: ExecutionToolRequest[]
  mcpClientClosed: boolean
  // createMcpClient の呼び出しごとの 1 行。生成数と close タイミングの検証用。
  mcpClients: McpClientCall[]
  mcpClientToolOptions: {
    toolModels: Readonly<Record<string, string>>
    toolReasoningEfforts: Readonly<Record<string, string>>
    subagentExecution?: {
      executionId: string
      definitionKey: string
    }
  }[]
  capturedDeadlineSignal: AbortSignal | undefined
  capturedAgentSignal: AbortSignal | undefined
}

const buildDeps = (
  options: BuildDepsOptions,
): { deps: StrategyAgentDeps; calls: Calls } => {
  const calls: Calls = {
    taskExecutionSnapshotFetchCount: 0,
    createChatModelCallCount: 0,
    buildPhaseAgentCallCount: 0,
    executionToolRequests: [],
    mcpClientClosed: false,
    mcpClients: [],
    mcpClientToolOptions: [],
    capturedDeadlineSignal: undefined,
    capturedAgentSignal: undefined,
  }
  const chatModel = new FakeChatModel({})

  const deps: StrategyAgentDeps = {
    fetchAgentConfig: (key) => {
      calls.fetchAgentConfigKey = key
      return okAsync({
        ...AGENT_CONFIG,
        agentGraph: options.agentGraph ?? AGENT_CONFIG.agentGraph,
      })
    },
    fetchTaskExecutionSnapshot: () => {
      calls.taskExecutionSnapshotFetchCount++
      return Promise.resolve(ok(options.taskSnapshot))
    },
    fetchSubagentDefinition:
      options.fetchSubagentDefinition ??
      (() => errAsync(new Error('unexpected subagent definition fetch'))),
    createMcpClient: (
      _strategyId,
      _strategyTaskId,
      executionId,
      toolModels,
      subagentExecution,
      toolReasoningEfforts,
    ): McpToolsClient => {
      calls.mcpClientToolOptions.push({
        toolModels,
        toolReasoningEfforts: toolReasoningEfforts ?? {},
        ...(subagentExecution !== undefined ? { subagentExecution } : {}),
      })
      const client: McpClientCall = {
        executionId,
        executionToolRequests: [],
        closed: false,
        ...(subagentExecution !== undefined ? { subagentExecution } : {}),
      }
      calls.mcpClients.push(client)
      return {
        getTools: () => Promise.resolve([...(options.tools ?? [])]),
        callExecutionTool: (request) => {
          calls.executionToolRequests.push(request)
          client.executionToolRequests?.push(request)
          return Promise.resolve(
            ok(
              request.name === 'execute_operation'
                ? {
                    input_payload: { id: 'synthetic-input-payload' },
                    output_payload: { id: 'synthetic-output-payload' },
                    exit_code: 0,
                    stderr: '',
                  }
                : request.name === 'read_execution_payload'
                  ? {
                      payload_id: request.arguments.payload_id,
                      pointer: request.arguments.pointer,
                      data: [],
                      cursor: request.arguments.cursor,
                      next_cursor: null,
                      total_count: 0,
                      digest: 'synthetic-digest',
                    }
                  : {},
            ),
          )
        },
        reserveModelCall: () => Promise.resolve(),
        reserveSubagentRun: () => Promise.resolve(),
        transitionReservation: () => Promise.resolve(),
        close: () => {
          calls.mcpClientClosed = true
          client.closed = true
          return Promise.resolve()
        },
      }
    },
    createChatModel: () => {
      calls.createChatModelCallCount++
      return chatModel
    },
    buildPhaseAgent: (buildOptions) => {
      calls.buildPhaseAgentCallCount++
      calls.capturedDeadlineSignal = buildOptions.deadlineSignal
      calls.capturedAgentSignal = buildOptions.agentSignal
      options.onBuildPhaseAgentOptions?.(buildOptions)
      return {
        invoke: (input) =>
          options.buildPhaseAgentInvoke !== undefined
            ? options.buildPhaseAgentInvoke(input, calls, buildOptions)
            : Promise.resolve({ structuredResponse: {} }),
      }
    },
  }

  return { deps, calls }
}

const buildPhaseAgentUnderTest = (
  deps: StrategyAgentDeps,
  options: Omit<BuildPhaseAgentOptions, 'mcpTools' | 'responseSchema'> & {
    readonly mcpTools?: BuildPhaseAgentOptions['mcpTools']
  },
): CompiledPhaseAgent =>
  deps.buildPhaseAgent({
    ...options,
    mcpTools: options.mcpTools ?? [],
    responseSchema: {
      type: 'object',
      properties: {
        status: { type: 'string' },
        message: { type: 'string' },
      },
      required: ['status', 'message'],
    },
  })

type PhaseAgentResult = Awaited<ReturnType<CompiledPhaseAgent['invoke']>>

const normalizeSuccessfulRetry = (
  result: PhaseAgentResult,
  requestBodies: readonly string[],
) => ({
  structuredResponse: result.structuredResponse,
  requestBodies,
})

const normalizeSuccessfulRetryWithCallCount = (
  result: PhaseAgentResult,
  requestBodies: readonly string[],
  callCount: number,
) => ({
  ...normalizeSuccessfulRetry(result, requestBodies),
  callCount,
})

const normalizeModelCallOutcome = (
  callCount: number,
  status: 'resolved' | 'rejected',
  error: unknown,
) => ({
  callCount,
  status,
  errorName: error instanceof Error ? error.name : undefined,
  message: error instanceof Error ? error.message : undefined,
})

const normalizeSuccessfulRetryWithWarnings = (
  result: PhaseAgentResult,
  requestBodies: readonly string[],
  retryWarnings: readonly {
    readonly name: string
    readonly message: string
  }[],
) => ({
  ...normalizeSuccessfulRetry(result, requestBodies),
  retryWarnings,
})

const normalizeReasoningReplay = (
  structuredResponse: unknown,
  requestMessages: readonly unknown[][],
) => ({ structuredResponse, requestMessages })

const normalizeTruncatedResponseRetry = (
  result: PhaseAgentResult,
  callCount: number,
  retryRequestMatches: boolean,
  replayedToolConversation: unknown,
) => ({
  structuredResponse: result.structuredResponse,
  callCount,
  retryRequestMatches,
  replayedToolConversation,
})

const normalizeAttemptOutcome = (callCount: number, outcome: string) => ({
  callCount,
  outcome,
})

const normalizeTimedRetry = (
  result: PhaseAgentResult,
  requestBodies: readonly string[],
  signals: readonly (AbortSignal | undefined)[],
) => ({
  ...normalizeSuccessfulRetry(result, requestBodies),
  signalsAborted: signals.map((signal) => signal?.aborted ?? false),
  signalsAreDistinct: signals[0] !== signals[1],
})

const normalizeDeadlineOutcome = <T>(
  callCount: number,
  outcome: string,
  signal: AbortSignal | undefined,
  warnCalls: T,
) => ({
  callCount,
  outcome,
  signalAborted: signal?.aborted ?? false,
  warnCalls,
})

describe('runStrategyAgent', () => {
  it('passes the as_of time to the phase agent when agent_graph is configured', async () => {
    let invokedMessages: unknown
    const { deps } = buildDeps({
      agentGraph:
        'phases:\n  - key: p\n    label: P\n    model: m\n    prompt: do p\n',
      buildPhaseAgentInvoke: (input) => {
        invokedMessages = input.messages
        return Promise.resolve({ structuredResponse: {} })
      },
    })

    await runStrategyAgent(
      deps,
      buildRunInput({ asOf: new Date('2026-01-02T03:04:05Z') }),
    )

    expect(invokedMessages).toEqual([
      new HumanMessage(
        [
          [
            '基準時刻 (as_of): 2026-01-02T03:04:05.000Z',
            'これは実行の論理的な基準時刻であり、参照するデータがすべてこの時刻のものであることは保証されない。',
            'do the thing',
          ].join('\n\n'),
          'この巡回は p の順に進む。あなたは p を担当する。依頼のうち他の phase の担当分は、後の phase が行う',
          'do p',
        ].join('\n\n---\n\n'),
      ),
    ])
  })

  it('fetches the agent config and runs the configured graph', async () => {
    const mcpTools = [buildFakeTool('query_data'), buildFakeTool('write_note')]
    const { deps } = buildDeps({ tools: mcpTools })

    const result = await runStrategyAgent(deps, buildRunInput())

    expect(result).toEqual({
      status: 'completed',
      message: '1フェーズの実行が完了しました (Work)',
    })
  })

  it('uses a task-only MCP execution ID when resolving a prior output', async () => {
    const { deps, calls } = buildDeps({
      agentGraph: `phases:
  - key: source
    label: Source
    kind: operation
    operation: evaluate_saved_code
    code_id: demo-source
    output: {}
  - key: consume
    label: Consume
    model: demo-consumer-model
    prompt: Read the selected payload page.
    input:
      rows:
        prior_output:
          phase: source
          pointer: /value/items
          cursor: 1
          limit: 2
    output: {}
`,
      buildPhaseAgentInvoke: () => Promise.resolve({ structuredResponse: {} }),
    })

    const result = await runStrategyAgent(deps, buildRunInput())
    const label = createFirstOccurrenceLabeler('execution-step-id')
    const taskOnlyClient = calls.mcpClients.find(
      (client) => client.executionId === 'task-1',
    )
    const normalizeExecutionId = (executionId: string): string => {
      const [taskId, stepId] = executionId.split(':')
      if (stepId === undefined) return executionId
      return UUID_PATTERN.test(stepId)
        ? `${String(taskId)}:${label(stepId)}`
        : `${String(taskId)}:<invalid-step-id>`
    }
    expect(
      Array.of<unknown>(
        result,
        calls.mcpClients.map((client) =>
          normalizeExecutionId(client.executionId),
        ),
        taskOnlyClient?.executionToolRequests ?? [],
      ),
    ).toEqual([
      {
        status: 'completed',
        message: '2フェーズの実行が完了しました (Source → Consume)',
      },
      [
        'task-1:<execution-step-id-1>',
        'task-1',
        'task-1:<execution-step-id-2>',
      ],
      [
        {
          name: 'read_execution_payload',
          arguments: {
            payload_id: 'synthetic-output-payload',
            pointer: '/value/items',
            cursor: 1,
            limit: 2,
          },
        },
      ],
    ])
  })

  it('passes phase MCP tools to the compiled-agent builder', async () => {
    const mcpTools = [buildFakeTool('query_data'), buildFakeTool('write_note')]
    const buildOptions: BuildPhaseAgentOptions[] = []
    const { deps } = buildDeps({
      tools: mcpTools,
      onBuildPhaseAgentOptions: (options) => buildOptions.push(options),
    })

    await runStrategyAgent(deps, buildRunInput())

    expect(
      buildOptions.map((options) => ({
        toolNames: options.tools.map((tool) => tool.name),
        mcpToolNames: options.mcpTools.map((tool) => tool.name),
      })),
    ).toEqual([
      {
        toolNames: ['query_data', 'write_note'],
        mcpToolNames: ['query_data', 'write_note'],
      },
    ])
  })

  it.each([
    {
      name: 'configured tool_models',
      agentGraph: `tool_models:\n  search_web: example-model-search\n  query_youtube: example-model-youtube\n${AGENT_GRAPH}`,
      expectedToolModels: {
        search_web: 'example-model-search',
        query_youtube: 'example-model-youtube',
      },
    },
    {
      name: 'omitted tool_models',
      agentGraph: AGENT_GRAPH,
      expectedToolModels: {},
      expectedToolReasoningEfforts: {},
    },
    {
      name: 'configured tool_reasoning_efforts',
      agentGraph: `tool_reasoning_efforts:
  read_page: low
${AGENT_GRAPH}`,
      expectedToolModels: {},
      expectedToolReasoningEfforts: { read_page: 'low' },
    },
  ])(
    'passes $name to the MCP client',
    async ({
      agentGraph,
      expectedToolModels,
      expectedToolReasoningEfforts = {},
    }) => {
      const { deps, calls } = buildDeps({ agentGraph })

      await runStrategyAgent(deps, buildRunInput())

      expect(calls.mcpClientToolOptions).toEqual([
        {
          toolModels: expectedToolModels,
          toolReasoningEfforts: expectedToolReasoningEfforts,
        },
      ])
    },
  )

  it('executes the snapshotted saved operation without starting an LLM phase', async () => {
    const { deps, calls } = buildDeps({
      taskSnapshot: {
        agentConfig: {
          ...AGENT_CONFIG,
          agentGraph: `phases:
  - key: evaluate
    label: Evaluate
    kind: operation
    operation: evaluate_saved_code
    code_id: snapshot-code
    input:
      factor:
        literal: 3
`,
        },
        subagentDefinitions: new Map(),
      },
    })

    const result = await runStrategyAgent(deps, buildRunInput())

    const actual = Array.of<unknown>(
      result,
      calls.fetchAgentConfigKey,
      calls.taskExecutionSnapshotFetchCount,
      calls.createChatModelCallCount,
      calls.buildPhaseAgentCallCount,
      calls.executionToolRequests,
    )

    expect(actual).toEqual([
      {
        status: 'completed',
        message: '1フェーズの実行が完了しました (Evaluate)',
      },
      undefined,
      1,
      0,
      0,
      [
        {
          name: 'execute_operation',
          arguments: {
            name: 'snapshot-code',
            args: { factor: 3 },
            payload_inputs: [],
          },
        },
      ],
    ])
  })

  it('passes the given purpose straight through to fetchAgentConfig instead of the default', async () => {
    const { deps, calls } = buildDeps({})

    await runStrategyAgent(deps, buildRunInput({ purpose: 'purpose-a' }))

    expect(calls.fetchAgentConfigKey).toEqual({
      purpose: 'purpose-a',
    })
  })

  it('fails when agent_graph is not configured', async () => {
    const { deps } = buildDeps({ agentGraph: '' })

    const result = await runStrategyAgent(deps, buildRunInput())

    expect(result).toEqual({
      status: 'failed',
      message: 'agent_graph is not configured',
      errorKind: 'agent_error',
    })
  })

  it('maps a thrown usage-limit error from a phase to error_kind usage_limit', async () => {
    const { deps } = buildDeps({
      buildPhaseAgentInvoke: () =>
        Promise.reject(
          Object.assign(new Error('rate limited'), {
            rateLimitType: 'capacity',
          }),
        ),
    })

    const result = await runStrategyAgent(deps, buildRunInput())

    expect(result).toEqual({
      status: 'failed',
      message: 'フェーズ「Work」(work) の実行に失敗しました: rate limited',
      errorKind: 'usage_limit',
    })
  })

  it('maps rate limits wrapped by real createAgent to usage_limit', async () => {
    const actual = await Promise.all(
      (['wait', 'stop', 'capacity'] as const).map(async (rateLimitType) => {
        const agent = createAgent({
          model: new RateLimitedChatModel(rateLimitType),
          middleware: [
            createMiddleware({
              name: 'outer-wrapper',
              wrapModelCall: (request, handler) => handler(request),
            }),
            createMiddleware({
              name: 'inner-wrapper',
              wrapModelCall: (request, handler) => handler(request),
            }),
          ],
        })
        const wrappedError = await agent
          .invoke({ messages: [new HumanMessage('example prompt')] })
          .then(
            () => new Error('rate-limit model unexpectedly succeeded'),
            (error: unknown) =>
              error instanceof Error ? error : new Error(String(error)),
          )
        const { deps } = buildDeps({
          buildPhaseAgentInvoke: () => Promise.reject(wrappedError),
        })

        return await runStrategyAgent(deps, buildRunInput())
      }),
    )

    expect(actual).toEqual([
      {
        status: 'failed',
        message: 'フェーズ「Work」(work) の実行に失敗しました: rate limited',
        errorKind: 'usage_limit',
      },
      {
        status: 'failed',
        message: 'フェーズ「Work」(work) の実行に失敗しました: rate limited',
        errorKind: 'usage_limit',
      },
      {
        status: 'failed',
        message: 'フェーズ「Work」(work) の実行に失敗しました: rate limited',
        errorKind: 'usage_limit',
      },
    ])
  })

  it('maps a generic thrown phase error to error_kind agent_error', async () => {
    const { deps } = buildDeps({
      buildPhaseAgentInvoke: () =>
        Promise.reject(new Error('mcp tool blew up')),
    })

    const result = await runStrategyAgent(deps, buildRunInput())

    expect(result).toEqual({
      status: 'failed',
      message: 'フェーズ「Work」(work) の実行に失敗しました: mcp tool blew up',
      errorKind: 'agent_error',
    })
  })

  it('maps a fetchAgentConfig error', async () => {
    const { deps } = buildDeps({})
    const fetchError = new Error(
      'failed to fetch agent config for strategy strategy-1: 500',
    )

    const result = await runStrategyAgent(
      { ...deps, fetchAgentConfig: () => errAsync(fetchError) },
      buildRunInput(),
    )

    expect(result).toEqual({
      status: 'failed',
      message: fetchError.message,
      errorKind: 'agent_error',
    })
  })

  it('delegates to runAgentGraph when agent_graph is configured', async () => {
    const { deps } = buildDeps({
      agentGraph:
        'phases:\n  - key: p\n    label: P\n    model: m\n    prompt: do p\n',
    })

    const result = await runStrategyAgent(deps, buildRunInput())

    expect(result).toEqual({
      status: 'completed',
      message: '1フェーズの実行が完了しました (P)',
    })
  })

  it('forwards onStepsChanged through to runAgentGraph when agent_graph is configured', async () => {
    const { deps } = buildDeps({
      agentGraph:
        'phases:\n  - key: p\n    label: P\n    model: m\n    prompt: do p\n',
    })
    const notifications: (readonly StrategyTaskStep[])[] = []

    const result = await runStrategyAgent(
      deps,
      buildRunInput({ onStepsChanged: (steps) => notifications.push(steps) }),
    )

    expect(result).toEqual({
      status: 'completed',
      message: '1フェーズの実行が完了しました (P)',
    })
    expect(notifications.map(normalizeStepTimestamps)).toEqual([
      [
        {
          phaseKey: 'p',
          executionStepId: '<execution-step-id-1>',
          label: 'P',
          model: 'm',
          status: 'running',
          startedAt: '<started-at>',
          traceId: NOOP_TRACE_ID,
          spanId: NOOP_SPAN_ID,
        },
      ],
      [
        {
          phaseKey: 'p',
          executionStepId: '<execution-step-id-1>',
          label: 'P',
          model: 'm',
          status: 'completed',
          output: {},
          startedAt: '<started-at>',
          finishedAt: '<finished-at>',
          traceId: NOOP_TRACE_ID,
          spanId: NOOP_SPAN_ID,
        },
      ],
    ])
  })

  it('forwards deadlineSignal through to runAgentGraph (and then buildPhaseAgent) when agent_graph is configured', async () => {
    const controller = new AbortController()
    const { deps, calls } = buildDeps({
      agentGraph:
        'phases:\n  - key: p\n    label: P\n    model: m\n    prompt: do p\n',
    })

    const result = await runStrategyAgent(
      deps,
      buildRunInput({ deadlineSignal: controller.signal }),
    )

    const actual = Array.of<unknown>(
      result,
      calls.capturedDeadlineSignal,
      calls.capturedAgentSignal,
    )

    expect(actual).toEqual([
      {
        status: 'completed',
        message: '1フェーズの実行が完了しました (P)',
      },
      controller.signal,
      undefined,
    ])
  })

  it('skips a completed phase on resume when a valid resume step is provided', async () => {
    let buildPhaseAgentInvokeCalls = 0
    const { deps } = buildDeps({
      agentGraph:
        'phases:\n  - key: p\n    label: P\n    model: m\n    prompt: do p\n',
      buildPhaseAgentInvoke: () => {
        buildPhaseAgentInvokeCalls++
        return Promise.resolve({ structuredResponse: {} })
      },
    })
    const resumeSteps: unknown[] = [
      {
        phase_key: 'p',
        execution_step_id: '11111111-1111-1111-1111-111111111111',
        label: 'P',
        model: 'm',
        status: 'completed',
        output: { note: 'from-resume' },
        started_at: '2020-01-01T00:00:00.000Z',
        finished_at: '2020-01-01T00:00:01.000Z',
        trace_id: 'trace-1',
        span_id: 'span-1',
      },
    ]

    const result = await runStrategyAgent(deps, buildRunInput({ resumeSteps }))

    expect(result).toEqual({
      status: 'completed',
      message: '1フェーズの実行が完了しました (P)',
    })
    expect(buildPhaseAgentInvokeCalls).toBe(0)
  })

  it('ignores resume steps that fail schema validation and runs the phase fresh', async () => {
    let buildPhaseAgentInvokeCalls = 0
    const { deps } = buildDeps({
      agentGraph:
        'phases:\n  - key: p\n    label: P\n    model: m\n    prompt: do p\n',
      buildPhaseAgentInvoke: () => {
        buildPhaseAgentInvokeCalls++
        return Promise.resolve({ structuredResponse: {} })
      },
    })
    // phase_key など必須フィールドを欠いており strategyTaskStepJsonSchema を通らない。
    const resumeSteps: unknown[] = [{ status: 'completed' }]

    const result = await runStrategyAgent(deps, buildRunInput({ resumeSteps }))

    expect(result).toEqual({
      status: 'completed',
      message: '1フェーズの実行が完了しました (P)',
    })
    expect(buildPhaseAgentInvokeCalls).toBe(1)
  })

  it('opens one MCP client per graph step and closes it before the next step starts', async () => {
    const snapshots: McpClientCall[][] = []
    const { deps, calls } = buildDeps({
      agentGraph: [
        'phases:',
        '  - key: plan',
        '    label: Plan',
        '    model: m',
        '    prompt: do plan',
        '  - key: work',
        '    label: Work',
        '    model: m',
        '    prompt: do work',
        '    for_each: plan.items',
        '    max_parallel: 1',
        '',
      ].join('\n'),
      buildPhaseAgentInvoke: (_input, currentCalls) => {
        snapshots.push(currentCalls.mcpClients.map((c) => ({ ...c })))
        return Promise.resolve({ structuredResponse: { items: ['a', 'b'] } })
      },
    })

    const result = await runStrategyAgent(deps, buildRunInput())

    // ステップ ID は crypto.randomUUID() 由来のため、出現順に番号を振って比較する。
    const label = createFirstOccurrenceLabeler('step')
    const normalize = (clients: readonly McpClientCall[]): McpClientCall[] =>
      clients.map((client) => {
        const [prefix, stepId] = client.executionId.split(':')
        expect(stepId).toMatch(UUID_PATTERN)
        return {
          executionId: `${String(prefix)}:${label(String(stepId))}`,
          closed: client.closed,
        }
      })

    expect.soft(result).toEqual({
      status: 'completed',
      message: '2フェーズの実行が完了しました (Plan → Work)',
    })
    expect.soft(snapshots.map(normalize)).toEqual([
      [{ executionId: 'task-1:<step-1>', closed: false }],
      [
        { executionId: 'task-1:<step-1>', closed: true },
        { executionId: 'task-1:<step-2>', closed: false },
      ],
      [
        { executionId: 'task-1:<step-1>', closed: true },
        { executionId: 'task-1:<step-2>', closed: true },
        { executionId: 'task-1:<step-3>', closed: false },
      ],
    ])
    expect.soft(normalize(calls.mcpClients)).toEqual([
      { executionId: 'task-1:<step-1>', closed: true },
      { executionId: 'task-1:<step-2>', closed: true },
      { executionId: 'task-1:<step-3>', closed: true },
    ])
  })

  it('resets max_subagent_runs for each for_each step', async () => {
    const definition: SubagentDefinition = {
      key: 'helper',
      description: 'Investigate one item',
      model: 'example-model-child',
      prompt: 'Return a conclusion for the requested item.',
      tools: ['search_web'],
      timeoutMinutes: 5,
      maxModelCalls: 3,
      toolLimits: { search_web: 2 },
      output: {
        required: ['conclusion'],
        conclusion: { type: 'string' },
      },
    }
    const runsPerStep: number[] = []
    const outputsPerStep: unknown[][] = []
    const { deps, calls } = buildDeps({
      tools: [buildFakeTool('search_web')],
      fetchSubagentDefinition: () => okAsync(definition),
      agentGraph: [
        'tool_reasoning_efforts:',
        '  read_page: low',
        'phases:',
        '  - key: plan',
        '    label: Plan',
        '    model: example-model-plan',
        '    prompt: Plan items',
        '    tools: []',
        '    output:',
        '      items:',
        '        type: array',
        '        items: { type: string }',
        '  - key: work',
        '    label: Work',
        '    model: example-model-work',
        '    prompt: Work on each item',
        '    for_each: plan.items',
        '    max_parallel: 1',
        '    subagents: [helper]',
        '    max_subagent_runs: 2',
        '    tools: []',
        '',
      ].join('\n'),
      buildPhaseAgentInvoke: async (_input, _calls, buildOptions) => {
        const runSubagentTool = buildOptions.tools.find(
          (tool) => tool.name === 'run_subagent',
        )
        if (runSubagentTool !== undefined) {
          const outputs: unknown[] = []
          for (let run = 0; run < 2; run++) {
            outputs.push(
              await runSubagentTool.invoke({
                key: 'helper',
                brief: 'Investigate the current item.',
              }),
            )
          }
          runsPerStep.push(outputs.length)
          outputsPerStep.push(outputs)
          return { structuredResponse: {} }
        }
        if (buildOptions.tools.some((tool) => tool.name === 'search_web')) {
          return { structuredResponse: { conclusion: 'Evidence found.' } }
        }
        return { structuredResponse: { items: ['first', 'second'] } }
      },
    })

    const result = await runStrategyAgent(deps, buildRunInput())

    const actual = Array.of<unknown>(
      result,
      runsPerStep,
      outputsPerStep,
      calls.mcpClients.filter(
        (client) => client.subagentExecution !== undefined,
      ).length,
      calls.mcpClientToolOptions
        .filter((client) => client.subagentExecution !== undefined)
        .map((client) => client.toolReasoningEfforts),
    )

    expect(actual).toEqual([
      {
        status: 'completed',
        message: '2フェーズの実行が完了しました (Plan → Work)',
      },
      [2, 2],
      [
        [{ conclusion: 'Evidence found.' }, { conclusion: 'Evidence found.' }],
        [{ conclusion: 'Evidence found.' }, { conclusion: 'Evidence found.' }],
      ],
      4,
      [
        { read_page: 'low' },
        { read_page: 'low' },
        { read_page: 'low' },
        { read_page: 'low' },
      ],
    ])
  })

  it('fails fast on malformed agent_graph without invoking any agent', async () => {
    const { deps } = buildDeps({
      agentGraph: 'phases: [',
      buildPhaseAgentInvoke: () =>
        Promise.reject(new Error('should not be invoked')),
    })

    const result = await runStrategyAgent(deps, buildRunInput())

    expect(result).toEqual({
      status: 'failed',
      message: 'agent_graph is not valid YAML',
      errorKind: 'agent_error',
    })
  })
})

describe('createStrategyAgentDeps', () => {
  const baseConfig = {
    backendApiBaseUrl: 'http://t-rader-backend/',
    llmApiKey: 'test-key',
    genAiProviderName: 'opencode',
    llmCallTimeoutMs: 600_000,
  }

  const expectChatOpenAI = (model: BaseChatModel) => {
    if (!(model instanceof ChatOpenAI)) throw new Error('expected ChatOpenAI')
    return model
  }

  it('sets the tool timeout and strategy headers when creating an MCP client', () => {
    createStrategyAgentDeps(baseConfig).createMcpClient(
      'strategy-1',
      '22222222-2222-2222-2222-222222222222',
      'task-1:step-1',
      { search_web: 'example-model-search' },
      undefined,
      { read_page: 'low' },
    )

    expect(capturedMcpClientConfig).toEqual({
      defaultToolTimeout: 150_000,
      mcpServers: {
        strategy: {
          url: 'http://t-rader-backend/mcp/strategy',
          headers: {
            'x-strategy-id': 'strategy-1',
            'x-strategy-task-id': '22222222-2222-2222-2222-222222222222',
            'x-execution-id': 'task-1:step-1',
            'x-tool-models': '{"search_web":"example-model-search"}',
            'x-tool-reasoning-efforts': '{"read_page":"low"}',
          },
        },
      },
    })
  })

  it('uses a task-only execution ID in the strategy MCP header', () => {
    createStrategyAgentDeps(baseConfig).createMcpClient(
      'strategy-1',
      '22222222-2222-2222-2222-222222222222',
      'task-1',
      {},
    )

    expect(capturedMcpClientConfig).toEqual({
      defaultToolTimeout: 150_000,
      mcpServers: {
        strategy: {
          url: 'http://t-rader-backend/mcp/strategy',
          headers: {
            'x-strategy-id': 'strategy-1',
            'x-strategy-task-id': '22222222-2222-2222-2222-222222222222',
            'x-execution-id': 'task-1',
            'x-tool-models': '{}',
          },
        },
      },
    })
  })

  it('sends the subagent execution identity as separate headers', () => {
    createStrategyAgentDeps(baseConfig).createMcpClient(
      'strategy-1',
      '22222222-2222-2222-2222-222222222222',
      'task-1:step-1',
      {},
      { executionId: 'subagent-run-1', definitionKey: 'researcher' },
    )

    expect(capturedMcpClientConfig).toEqual({
      defaultToolTimeout: 150_000,
      mcpServers: {
        strategy: {
          url: 'http://t-rader-backend/mcp/strategy',
          headers: {
            'x-strategy-id': 'strategy-1',
            'x-strategy-task-id': '22222222-2222-2222-2222-222222222222',
            'x-execution-id': 'task-1:step-1',
            'x-tool-models': '{}',
            'x-subagent-execution-id': 'subagent-run-1',
            'x-subagent-definition-key': 'researcher',
          },
        },
      },
    })
  })

  it('creates a chat model defaulted to the OpenCode Go base URL', () => {
    const deps = createStrategyAgentDeps(baseConfig)

    const model = expectChatOpenAI(deps.createChatModel('test-model'))

    expect(model.clientConfig.baseURL).toBe('https://opencode.ai/zen/go/v1')
  })

  it('accepts a base URL override', () => {
    const deps = createStrategyAgentDeps({
      ...baseConfig,
      llmBaseUrl: 'https://litellm.example.com/v1',
    })

    const model = expectChatOpenAI(deps.createChatModel('test-model'))

    expect(model.clientConfig.baseURL).toBe('https://litellm.example.com/v1')
  })

  it('configures the chat model with the configured call timeout', () => {
    const deps = createStrategyAgentDeps({
      ...baseConfig,
      llmCallTimeoutMs: 123_000,
    })

    const model = expectChatOpenAI(deps.createChatModel('test-model'))

    expect(model.timeout).toBe(123_000)
  })

  it('disables retries so a single call is bounded by the configured timeout', () => {
    const deps = createStrategyAgentDeps(baseConfig)

    const model = expectChatOpenAI(deps.createChatModel('test-model'))

    // eslint-disable-next-line @typescript-eslint/no-unsafe-type-assertion -- caller.maxRetries は @langchain/core の型定義上 protected だが、ChatOpenAI に渡した maxRetries が実際に反映される唯一の観測点のため構造的に narrowing する。
    const caller = model.caller as unknown as { maxRetries: number }
    expect(caller.maxRetries).toBe(0)
  })

  it('omits reasoning when no reasoning effort is given', () => {
    const deps = createStrategyAgentDeps(baseConfig)

    const model = expectChatOpenAI(deps.createChatModel('test-model'))

    expect(model.reasoning).toBeUndefined()
  })

  it('passes the reasoning effort through to the chat model', () => {
    const deps = createStrategyAgentDeps(baseConfig)

    const model = expectChatOpenAI(
      deps.createChatModel('test-model', { reasoningEffort: 'high' }),
    )

    expect(model.reasoning).toEqual({ effort: 'high' })
  })

  const buildStubModel = (
    fetch: ChatOpenAIFetch,
    streaming = false,
  ): ChatOpenAI =>
    createStubChatModel(fetch, {
      model: 'example-model-test-stream',
      streaming,
    })

  type ChatOpenAIRequestInit = Parameters<NonNullable<ChatOpenAIFetch>>[1]

  const getRequestBody = (init: ChatOpenAIRequestInit): string => {
    const body = init?.body
    if (typeof body !== 'string') throw new Error('expected string body')
    return body
  }

  const invokeWithHistory = async (
    messages: readonly BaseMessage[],
  ): Promise<unknown[]> => {
    let requestMessages: unknown[] = []
    const fetch: ChatOpenAIFetch = (_url, init) => {
      requestMessages = z
        .object({
          messages: z.array(z.record(z.string(), z.unknown())),
        })
        .parse(JSON.parse(getRequestBody(init))).messages
      return Promise.resolve(new Response('', { status: 500 }))
    }
    vi.stubGlobal('fetch', fetch)

    const deps = createStrategyAgentDeps(baseConfig)
    const model = deps.createChatModel('test-model')
    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [],
      systemPrompt: 'test system prompt',
    })
    await agent.invoke({ messages: [...messages] }).catch(() => undefined)
    return requestMessages
  }

  it.each([
    {
      name: 'replays saved reasoning on its assistant message',
      messages: [
        new HumanMessage('first input'),
        new AIMessage({
          content: 'intermediate response',
          additional_kwargs: { reasoning_content: 'synthetic reasoning' },
        }),
        new HumanMessage('follow-up input'),
      ],
      expected: [
        { role: 'system', content: 'test system prompt' },
        { role: 'user', content: 'first input' },
        {
          role: 'assistant',
          content: 'intermediate response',
          reasoning_content: 'synthetic reasoning',
        },
        { role: 'user', content: 'follow-up input' },
      ],
    },
    {
      name: 'leaves assistant messages without saved reasoning unchanged',
      messages: [
        new HumanMessage('first input'),
        new AIMessage('intermediate response'),
        new HumanMessage('follow-up input'),
      ],
      expected: [
        { role: 'system', content: 'test system prompt' },
        { role: 'user', content: 'first input' },
        { role: 'assistant', content: 'intermediate response' },
        { role: 'user', content: 'follow-up input' },
      ],
    },
    {
      name: 'replays saved reasoning on an assistant ChatMessage',
      messages: [
        new HumanMessage('first input'),
        new ChatMessage({
          content: 'intermediate response',
          role: 'assistant',
          additional_kwargs: { reasoning_content: 'synthetic reasoning' },
        }),
        new HumanMessage('follow-up input'),
      ],
      expected: [
        { role: 'system', content: 'test system prompt' },
        { role: 'user', content: 'first input' },
        {
          role: 'assistant',
          content: 'intermediate response',
          reasoning_content: 'synthetic reasoning',
        },
        { role: 'user', content: 'follow-up input' },
      ],
    },
    {
      name: 'keeps later reasoning aligned after an audio message',
      messages: [
        new HumanMessage('first input'),
        new AIMessage({
          content: 'spoken response',
          additional_kwargs: { audio: { id: 'synthetic-audio-id' } },
        }),
        new AIMessage({
          content: 'following response',
          additional_kwargs: { reasoning_content: 'synthetic reasoning' },
        }),
        new HumanMessage('follow-up input'),
      ],
      expected: [
        { role: 'system', content: 'test system prompt' },
        { role: 'user', content: 'first input' },
        { role: 'assistant', content: 'spoken response' },
        { role: 'assistant', audio: { id: 'synthetic-audio-id' } },
        {
          role: 'assistant',
          content: 'following response',
          reasoning_content: 'synthetic reasoning',
        },
        { role: 'user', content: 'follow-up input' },
      ],
    },
  ])('$name', async ({ messages, expected }) => {
    expect(await invokeWithHistory(messages)).toEqual(expected)
  })

  const getForcedSubmissionOutput = (
    structuredResponse: unknown,
    requestedToolCounts: readonly number[],
  ) => ({
    structuredResponse,
    requestedToolCounts,
    captures: normalizeCaptureWithFingerprintCalls(
      captureWithFingerprintMock.mock.calls,
    ),
  })

  const chatCompletionsRequestSchema = z.object({
    messages: z.array(z.object({ role: z.string(), content: z.unknown() })),
  })

  it('sends the system prompt as string content, not an array, over the wire', async () => {
    let requestBody: z.infer<typeof chatCompletionsRequestSchema> = {
      messages: [],
    }
    const model = buildStubModel((_url, init) => {
      const body = init?.body
      if (typeof body !== 'string') throw new Error('expected string body')
      requestBody = chatCompletionsRequestSchema.parse(JSON.parse(body))
      return Promise.resolve(new Response('', { status: 500 }))
    })
    const deps = createStrategyAgentDeps(baseConfig)

    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [],
      systemPrompt: 'you are a helpful bot',
    })
    // 実プロダクトでは 200 を返すが、ここでは request body を捕捉した時点で
    // 目的を達成しているため、この後の失敗レスポンス処理は捨ててよい。
    await agent
      .invoke({ messages: [new HumanMessage('hi')] })
      .catch(() => undefined)

    const systemMessage = requestBody.messages.find(
      (message) => message.role === 'system',
    )
    expect(systemMessage?.content).toBe('you are a helpful bot')
  })

  const toolCallRequestSchema = z.object({
    tools: z.array(z.object({ function: z.object({ name: z.string() }) })),
  })

  // OpenAI chat completions のレスポンス envelope は全呼び出しで不変。
  // このテストで実際に効くのは toolCall (どの tool を呼ぶか) だけ。
  const buildToolCallResponse = (
    callId: string,
    toolCall: { name: string | undefined; arguments: string },
  ): Response =>
    new Response(
      JSON.stringify({
        id: callId,
        model: 'example-model-test-stream',
        choices: [
          {
            index: 0,
            finish_reason: 'tool_calls',
            message: {
              role: 'assistant',
              content: null,
              tool_calls: [
                { id: callId, type: 'function', function: toolCall },
              ],
            },
          },
        ],
      }),
      { status: 200, headers: { 'content-type': 'application/json' } },
    )

  // 宣言済み tool から structured-output 用の動的な tool 名 (`extract-N` 等) を
  // 拾う。test 対象の agent は必ずこれを宣言するため、無ければテスト側のバグ。
  const pickStructuredOutputToolName = (
    tools: z.infer<typeof toolCallRequestSchema>['tools'],
    excludedToolNames: readonly string[] = ['search'],
  ): string => {
    const name = tools.find(
      (tool) => !excludedToolNames.includes(tool.function.name),
    )?.function.name
    if (name === undefined) {
      throw new Error('expected a structured-output tool to be declared')
    }
    return name
  }

  const buildStructuredOutputResponse = (
    callId: string,
    requestBody: string,
    excludedToolNames?: readonly string[],
  ): Response => {
    const { tools } = toolCallRequestSchema.parse(JSON.parse(requestBody))
    return buildToolCallResponse(callId, {
      name: pickStructuredOutputToolName(tools, excludedToolNames),
      arguments: JSON.stringify({ status: 'completed', message: 'done' }),
    })
  }

  const buildStructuredOutputStreamResponse = (
    callId: string,
    requestBody: string,
  ): Response => {
    const { tools } = toolCallRequestSchema.parse(JSON.parse(requestBody))
    const encoder = new TextEncoder()
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(
          encoder.encode(
            `data: ${JSON.stringify({
              id: callId,
              model: 'example-model-test-stream',
              choices: [
                {
                  index: 0,
                  finish_reason: null,
                  delta: {
                    role: 'assistant',
                    tool_calls: [
                      {
                        index: 0,
                        id: callId,
                        type: 'function',
                        function: {
                          name: pickStructuredOutputToolName(tools),
                          arguments: JSON.stringify({
                            status: 'completed',
                            message: 'done',
                          }),
                        },
                      },
                    ],
                  },
                },
              ],
            })}\n\n`,
          ),
        )
        controller.enqueue(
          encoder.encode(
            `data: ${JSON.stringify({
              id: callId,
              model: 'example-model-test-stream',
              choices: [{ index: 0, finish_reason: 'tool_calls', delta: {} }],
            })}\n\n`,
          ),
        )
        controller.enqueue(encoder.encode('data: [DONE]\n\n'))
        controller.close()
      },
    })
    return new Response(stream, {
      status: 200,
      headers: { 'content-type': 'text/event-stream' },
    })
  }

  const buildTruncatedModelStreamResponse = (callId: string): Response => {
    const encoder = new TextEncoder()
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(
          encoder.encode(
            `data: ${JSON.stringify({
              id: callId,
              model: 'example-model-test-stream',
              choices: [
                {
                  index: 0,
                  finish_reason: null,
                  delta: { role: 'assistant', content: 'partial response' },
                },
              ],
            })}\n\n`,
          ),
        )
        controller.enqueue(
          encoder.encode(
            `data: ${JSON.stringify({
              id: callId,
              model: 'example-model-test-stream',
              choices: [{ index: 0, finish_reason: 'length', delta: {} }],
            })}\n\n`,
          ),
        )
        controller.enqueue(encoder.encode('data: [DONE]\n\n'))
        controller.close()
      },
    })
    return new Response(stream, {
      status: 200,
      headers: { 'content-type': 'text/event-stream' },
    })
  }

  const buildRolelessModelStreamResponse = (callId: string): Response => {
    const encoder = new TextEncoder()
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(
          encoder.encode(
            `data: ${JSON.stringify({
              id: callId,
              model: 'example-model-test-stream',
              choices: [
                {
                  index: 0,
                  finish_reason: 'stop',
                  delta: { content: '' },
                },
              ],
            })}\n\n`,
          ),
        )
        controller.enqueue(encoder.encode('data: [DONE]\n\n'))
        controller.close()
      },
    })
    return new Response(stream, {
      status: 200,
      headers: { 'content-type': 'text/event-stream' },
    })
  }

  const buildPartialModelStreamResponse = (
    ending:
      | { readonly kind: 'sse-error' }
      | { readonly kind: 'read-error'; readonly message: string },
  ): Response => {
    const encoder = new TextEncoder()
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(
          encoder.encode(
            `data: ${JSON.stringify({
              id: 'call-1',
              model: 'example-model-test-stream',
              choices: [
                {
                  index: 0,
                  finish_reason: null,
                  delta: { role: 'assistant', content: 'partial' },
                },
              ],
            })}\n\n`,
          ),
        )
        if (ending.kind === 'sse-error') {
          controller.enqueue(
            encoder.encode(
              `data: ${JSON.stringify({
                error: {
                  message: 'stream interrupted',
                  type: 'server_error',
                },
              })}\n\n`,
            ),
          )
          controller.close()
          return
        }
        controller.error(new TypeError(ending.message))
      },
    })
    return new Response(stream, {
      status: 200,
      headers: { 'content-type': 'text/event-stream' },
    })
  }

  const buildToolCallStreamResponse = (
    callId: string,
    toolCall: { name: string; arguments: string },
  ): Response => {
    const encoder = new TextEncoder()
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(
          encoder.encode(
            `data: ${JSON.stringify({
              id: callId,
              model: 'example-model-test-stream',
              choices: [
                {
                  index: 0,
                  finish_reason: null,
                  delta: {
                    role: 'assistant',
                    tool_calls: [
                      {
                        index: 0,
                        id: callId,
                        type: 'function',
                        function: toolCall,
                      },
                    ],
                  },
                },
              ],
            })}\n\n`,
          ),
        )
        controller.enqueue(
          encoder.encode(
            `data: ${JSON.stringify({
              id: callId,
              model: 'example-model-test-stream',
              choices: [{ index: 0, finish_reason: 'tool_calls', delta: {} }],
            })}\n\n`,
          ),
        )
        controller.enqueue(encoder.encode('data: [DONE]\n\n'))
        controller.close()
      },
    })
    return new Response(stream, {
      status: 200,
      headers: { 'content-type': 'text/event-stream' },
    })
  }

  const buildReasoningToolCallStreamResponse = (callId: string): Response => {
    const encoder = new TextEncoder()
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        for (const delta of [
          {
            role: 'assistant',
            reasoning_content: 'synthetic ',
          },
          {
            reasoning_content: 'reasoning',
            tool_calls: [
              {
                index: 0,
                id: `${callId}-tool`,
                type: 'function',
                function: { name: 'search', arguments: '{}' },
              },
            ],
          },
        ]) {
          controller.enqueue(
            encoder.encode(
              `data: ${JSON.stringify({
                id: callId,
                model: 'example-model-test-stream',
                choices: [{ index: 0, finish_reason: null, delta }],
              })}\n\n`,
            ),
          )
        }
        controller.enqueue(
          encoder.encode(
            `data: ${JSON.stringify({
              id: callId,
              model: 'example-model-test-stream',
              choices: [{ index: 0, finish_reason: 'tool_calls', delta: {} }],
            })}\n\n`,
          ),
        )
        controller.enqueue(encoder.encode('data: [DONE]\n\n'))
        controller.close()
      },
    })
    return new Response(stream, {
      status: 200,
      headers: { 'content-type': 'text/event-stream' },
    })
  }

  it('replays reasoning joined from SSE deltas on the next model request', async () => {
    const capturedRequestSchema = z.object({
      messages: z.array(z.record(z.string(), z.unknown())),
    })
    const capturedRequests: z.infer<typeof capturedRequestSchema>[] = []
    const fetchImpl: ChatOpenAIFetch = (_url, init) => {
      const body = getRequestBody(init)
      capturedRequests.push(capturedRequestSchema.parse(JSON.parse(body)))
      const response =
        capturedRequests.length === 1
          ? buildReasoningToolCallStreamResponse('synthetic-response')
          : buildStructuredOutputStreamResponse(
              `synthetic-response-${String(capturedRequests.length)}`,
              body,
            )
      return Promise.resolve(response)
    }

    const deps = createStrategyAgentDeps(baseConfig)
    const agent = buildPhaseAgentUnderTest(deps, {
      model: buildStubModel(createReasoningContentAwareFetch(fetchImpl), true),
      tools: [buildFakeTool('search')],
      systemPrompt: 'test system prompt',
    })
    const result = await agent.invoke({ messages: [new HumanMessage('hi')] })

    expect(
      normalizeReasoningReplay(
        result.structuredResponse,
        capturedRequests.map(({ messages }) => messages),
      ),
    ).toEqual({
      structuredResponse: { status: 'completed', message: 'done' },
      requestMessages: [
        [
          { role: 'system', content: 'test system prompt' },
          { role: 'user', content: 'hi' },
        ],
        [
          { role: 'system', content: 'test system prompt' },
          { role: 'user', content: 'hi' },
          {
            role: 'assistant',
            content: '',
            tool_calls: [
              {
                id: 'synthetic-response-tool',
                type: 'function',
                function: { name: 'search', arguments: '{}' },
              },
            ],
            reasoning_content: 'synthetic reasoning',
          },
          {
            role: 'tool',
            tool_call_id: 'synthetic-response-tool',
            content: 'unused in these tests',
          },
        ],
      ],
    })
  }, 15_000)

  it('retries an output-truncated SSE response with the rejected tool result in context', async () => {
    const requestBodies: string[] = []
    let callCount = 0
    const model = buildStubModel((_url, init) => {
      callCount += 1
      const body = getRequestBody(init)
      requestBodies.push(body)
      if (callCount === 1) {
        return Promise.resolve(
          buildToolCallStreamResponse('synthetic-tool-call', {
            name: 'search',
            arguments: '{}',
          }),
        )
      }
      if (callCount === 2) {
        return Promise.resolve(
          buildTruncatedModelStreamResponse('synthetic-truncated-response'),
        )
      }
      return Promise.resolve(
        buildStructuredOutputStreamResponse(
          'synthetic-successful-response',
          body,
        ),
      )
    }, true)
    const failedTool = new DynamicStructuredTool({
      name: 'search',
      description: 'Returns a demo result.',
      schema: z.object({}),
      func: () => Promise.reject(new Error('synthetic tool failure')),
    })
    const deps = createStrategyAgentDeps(baseConfig)
    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [failedTool],
      systemPrompt: 'test system prompt',
    })

    const result = await agent.invoke({ messages: [new HumanMessage('hi')] })
    const requestMessages = requestBodies
      .slice(1)
      .map(
        (body) =>
          z
            .object({ messages: z.array(z.record(z.string(), z.unknown())) })
            .parse(JSON.parse(body)).messages,
      )
    const replayedToolConversation = requestMessages[0]?.filter(
      (message) =>
        message['role'] === 'assistant' || message['role'] === 'tool',
    )

    expect(
      normalizeTruncatedResponseRetry(
        result,
        callCount,
        requestBodies[1] === requestBodies[2],
        replayedToolConversation,
      ),
    ).toEqual({
      structuredResponse: { status: 'completed', message: 'done' },
      callCount: 3,
      retryRequestMatches: true,
      replayedToolConversation: [
        {
          role: 'assistant',
          content: '',
          tool_calls: [
            {
              id: 'synthetic-tool-call',
              type: 'function',
              function: { name: 'search', arguments: '{}' },
            },
          ],
        },
        {
          role: 'tool',
          tool_call_id: 'synthetic-tool-call',
          content: 'Error: synthetic tool failure\n Please fix your mistakes.',
        },
      ],
    })
  }, 15_000)

  it('envelopes MCP tools while preserving structured output on the compiled-agent path', async () => {
    const receivedArgs: unknown[] = []
    const mcpTool = new DynamicStructuredTool({
      name: 'search',
      description: 'Returns a demo result.',
      schema: z.object({
        query: z.string(),
        nullable: z.string().nullable(),
        omitted: z.string().optional(),
      }),
      responseFormat: 'content_and_artifact',
      func: (args) => {
        receivedArgs.push(args)
        return Promise.resolve(['search completed', { marker: 'retained' }])
      },
    })
    const inputArgs = { query: 'sample query', nullable: null }
    const requestBodies: string[] = []
    const fetchImpl: ChatOpenAIFetch = (_url, init) => {
      const body = getRequestBody(init)
      requestBodies.push(body)
      return Promise.resolve(
        requestBodies.length === 1
          ? buildToolCallResponse('call-1', {
              name: 'search',
              arguments: JSON.stringify({
                args_json: JSON.stringify(inputArgs),
              }),
            })
          : buildStructuredOutputResponse(
              `response-${String(requestBodies.length)}`,
              body,
            ),
      )
    }
    const deps = createStrategyAgentDeps(baseConfig)
    const agent = buildPhaseAgentUnderTest(deps, {
      model: buildStubModel(fetchImpl),
      tools: [mcpTool],
      mcpTools: [mcpTool],
      systemPrompt: 'test system prompt',
    })
    const result = await agent.invoke({
      messages: [new HumanMessage('continue')],
    })
    const requestTools = requestBodies.map(
      (body) =>
        z
          .object({
            tools: z.array(
              z.object({
                function: z.object({
                  name: z.string(),
                  description: z.string(),
                  parameters: z.record(z.string(), z.unknown()),
                }),
              }),
            ),
          })
          .parse(JSON.parse(body)).tools,
    )
    const originalSchema = convertToOpenAITool(mcpTool).function.parameters
    const envelopeParameters = {
      type: 'object',
      properties: {
        args_json: {
          type: 'string',
          description: 'The complete tool arguments encoded as a JSON object.',
        },
      },
      required: ['args_json'],
      additionalProperties: false,
    }

    const normalizeResult = () => ({
      toolNames: requestTools.map((tools) =>
        tools.map((tool) =>
          tool.function.name === 'search'
            ? 'search'
            : '<structured-output-tool>',
        ),
      ),
      envelopeParameters: requestTools.map(
        (tools) =>
          tools.find((tool) => tool.function.name === 'search')?.function
            .parameters,
      ),
      description: requestTools[0]?.find(
        (tool) => tool.function.name === 'search',
      )?.function.description,
      receivedArgs,
      structuredResponse: result.structuredResponse,
    })
    expect(normalizeResult()).toEqual({
      toolNames: [
        ['search', '<structured-output-tool>'],
        ['search', '<structured-output-tool>'],
      ],
      envelopeParameters: [envelopeParameters, envelopeParameters],
      description: [
        mcpTool.description,
        'Pass the complete tool arguments as a JSON object string in args_json.',
        `Original input JSON Schema: ${JSON.stringify(originalSchema)}`,
      ].join('\n\n'),
      receivedArgs: [inputArgs],
      structuredResponse: { status: 'completed', message: 'done' },
    })
  }, 15_000)

  it('records only successful tool results for required-tool tracking', async () => {
    const successfulTools: string[] = []
    const successfulTool = new DynamicStructuredTool({
      name: 'demo_tool_a',
      description: 'Returns a synthetic result.',
      schema: z.object({}),
      func: () => Promise.resolve('synthetic result'),
    })
    const failingTool = new DynamicStructuredTool({
      name: 'demo_tool_b',
      description: 'Returns a synthetic failure.',
      schema: z.object({}),
      func: () => Promise.reject(new Error('synthetic tool failure')),
    })
    const requestBodies: string[] = []
    const model = buildStubModel((_url, init) => {
      const body = getRequestBody(init)
      requestBodies.push(body)
      if (requestBodies.length === 1) {
        return Promise.resolve(
          buildToolCallResponse('call-1', {
            name: 'demo_tool_a',
            arguments: '{}',
          }),
        )
      }
      if (requestBodies.length === 2) {
        return Promise.resolve(
          buildToolCallResponse('call-2', {
            name: 'demo_tool_b',
            arguments: '{}',
          }),
        )
      }
      return Promise.resolve(
        buildStructuredOutputResponse('call-3', body, [
          'demo_tool_a',
          'demo_tool_b',
        ]),
      )
    })
    const agent = buildPhaseAgentUnderTest(
      createStrategyAgentDeps(baseConfig),
      {
        model,
        tools: [successfulTool, failingTool],
        systemPrompt: 'test system prompt',
        onToolSuccess: (toolName) => successfulTools.push(toolName),
      },
    )
    const result = await agent.invoke({
      messages: [new HumanMessage('process the synthetic input')],
    })

    const actual = Array.of<unknown>(result.structuredResponse, successfulTools)
    expect(actual).toEqual([
      { status: 'completed', message: 'done' },
      ['demo_tool_a'],
    ])
  }, 15_000)

  it('drops regular tools once MAX_MODEL_CALLS_PER_INVOKE is reached, forcing the structured-output tool', async () => {
    captureWithFingerprintMock.mockClear()
    const requestedToolCounts: number[] = []
    let modelCallLimitReached = false
    let callCount = 0
    const model = buildStubModel((_url, init) => {
      callCount += 1
      const body = init?.body
      if (typeof body !== 'string') throw new Error('expected string body')
      const { tools } = toolCallRequestSchema.parse(JSON.parse(body))
      requestedToolCounts.push(tools.length)
      // 通常 tool が外された最終ターンでは提出用 tool だけが残る。それ以外の
      // ターンでは常に search tool を呼び続け、自発的な提出をさせない。
      const isFinalTurn = tools.length === 1
      const toolCall = isFinalTurn
        ? {
            name: tools[0]?.function.name,
            arguments: JSON.stringify({
              status: 'completed',
              message: 'done',
            }),
          }
        : { name: 'search', arguments: '{}' }
      return Promise.resolve(
        buildToolCallResponse(`call-${String(callCount)}`, toolCall),
      )
    })
    const deps = createStrategyAgentDeps(baseConfig)

    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [buildFakeTool('search')],
      systemPrompt: 'you are a helpful bot',
      onModelCallLimitReached: () => {
        modelCallLimitReached = true
      },
    })
    const result = await agent.invoke({ messages: [new HumanMessage('hi')] })

    const actual = Array.of<unknown>(
      getForcedSubmissionOutput(result.structuredResponse, requestedToolCounts),
      modelCallLimitReached,
    )

    expect(actual).toEqual([
      {
        structuredResponse: { status: 'completed', message: 'done' },
        requestedToolCounts: [
          ...Array<number>(MAX_MODEL_CALLS_PER_INVOKE - 1).fill(2),
          1,
        ],
        captures: [
          {
            errorName: 'Error',
            errorMessage:
              'finalTurnMiddleware: forcing structured-output submission at model call 15',
            fingerprint: ['final-turn-middleware.forced-submission'],
            level: 'warning',
            extras: null,
          },
        ],
      },
      true,
    ])
  })

  it('enforces a shared per-subagent model-call budget', async () => {
    const requestedToolCounts: number[] = []
    let modelCallLimitReached = false
    let callCount = 0
    const modelCallBudget = { maxModelCalls: 2, count: 0 }
    const model = buildStubModel((_url, init) => {
      callCount += 1
      const body = init?.body
      if (typeof body !== 'string') throw new Error('expected string body')
      const { tools } = toolCallRequestSchema.parse(JSON.parse(body))
      requestedToolCounts.push(tools.length)
      const toolCall =
        tools.length === 1
          ? {
              name: tools[0]?.function.name,
              arguments: JSON.stringify({
                status: 'completed',
                message: 'done',
              }),
            }
          : { name: 'search', arguments: '{}' }
      return Promise.resolve(
        buildToolCallResponse(`call-${String(callCount)}`, toolCall),
      )
    })
    const agent = buildPhaseAgentUnderTest(
      createStrategyAgentDeps(baseConfig),
      {
        model,
        tools: [buildFakeTool('search')],
        systemPrompt: 'you are a helpful bot',
        modelCallBudget,
        onModelCallLimitReached: () => {
          modelCallLimitReached = true
        },
      },
    )
    const result = await agent.invoke({ messages: [new HumanMessage('hi')] })

    const actual = Array.of<unknown>(
      result.structuredResponse,
      requestedToolCounts,
      modelCallBudget,
      modelCallLimitReached,
    )

    expect(actual).toEqual([
      { status: 'completed', message: 'done' },
      [2, 1],
      { maxModelCalls: 2, count: 2 },
      true,
    ])
  })

  it('does not report a forced submission before regular or shared limits are reached', async () => {
    const run = async (
      modelCallBudget?: BuildPhaseAgentOptions['modelCallBudget'],
    ) => {
      let callCount = 0
      let modelCallLimitReached = false
      const model = buildStubModel((_url, init) => {
        callCount += 1
        return Promise.resolve(
          buildStructuredOutputResponse(
            `call-${String(callCount)}`,
            getRequestBody(init),
          ),
        )
      })
      const agent = buildPhaseAgentUnderTest(
        createStrategyAgentDeps(baseConfig),
        {
          model,
          tools: [buildFakeTool('search')],
          systemPrompt: 'you are a helpful bot',
          ...(modelCallBudget !== undefined ? { modelCallBudget } : {}),
          onModelCallLimitReached: () => {
            modelCallLimitReached = true
          },
        },
      )
      const result = await agent.invoke({ messages: [new HumanMessage('hi')] })
      return {
        structuredResponse: result.structuredResponse,
        callCount,
        modelCallLimitReached,
      }
    }
    const actual = await Promise.all([
      run(),
      run({ maxModelCalls: 2, count: 0 }),
    ])

    expect(actual).toEqual([
      {
        structuredResponse: { status: 'completed', message: 'done' },
        callCount: 1,
        modelCallLimitReached: false,
      },
      {
        structuredResponse: { status: 'completed', message: 'done' },
        callCount: 1,
        modelCallLimitReached: false,
      },
    ])
  })

  it('logs immediately when the model ends without a structured-output tool call', async () => {
    // モデルが構造化出力 tool を一切呼ばずプレーンな文章で終える応答。
    const model = buildStubModel(() =>
      Promise.resolve(
        new Response(
          JSON.stringify({
            id: 'call-1',
            model: 'example-model-test-stream',
            choices: [
              {
                index: 0,
                finish_reason: 'stop',
                message: { role: 'assistant', content: 'no tool for you' },
              },
            ],
          }),
          { status: 200, headers: { 'content-type': 'application/json' } },
        ),
      ),
    )
    const deps = createStrategyAgentDeps(baseConfig)

    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [buildFakeTool('search')],
      systemPrompt: 'you are a helpful bot',
    })

    const warnSpy = vi.spyOn(logger, 'warn').mockImplementation(() => undefined)
    try {
      const result = await agent.invoke({ messages: [new HumanMessage('hi')] })

      expect(result).toEqual({})
      expect(warnSpy.mock.calls).toEqual([
        [
          {},
          'modelResponseGuardMiddleware: model call ended without a structured-output tool call',
        ],
      ])
    } finally {
      warnSpy.mockRestore()
    }
  })

  it('logs an undeclared tool call immediately, then lets the model recover and submit structured output', async () => {
    let callCount = 0
    const model = buildStubModel((_url, init) => {
      callCount += 1
      const body = init?.body
      if (typeof body !== 'string') throw new Error('expected string body')
      const { tools } = toolCallRequestSchema.parse(JSON.parse(body))
      // 1 回目: 宣言されていない tool を呼ぶ。ToolNode がこれを自動で
      // エラーの ToolMessage に変換し、2 回目の呼び出しへつながる。
      if (callCount === 1) {
        return Promise.resolve(
          buildToolCallResponse('call-1', {
            name: 'ghost_tool',
            arguments: '{}',
          }),
        )
      }
      return Promise.resolve(
        buildToolCallResponse('call-2', {
          name: pickStructuredOutputToolName(tools),
          arguments: JSON.stringify({
            status: 'completed',
            message: 'done',
          }),
        }),
      )
    })
    const deps = createStrategyAgentDeps(baseConfig)

    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [buildFakeTool('search')],
      systemPrompt: 'you are a helpful bot',
    })

    const warnSpy = vi.spyOn(logger, 'warn').mockImplementation(() => undefined)
    try {
      const result = await agent.invoke({ messages: [new HumanMessage('hi')] })

      expect(result.structuredResponse).toEqual({
        status: 'completed',
        message: 'done',
      })
      expect(warnSpy.mock.calls).toEqual([
        [
          { undeclaredNames: ['ghost_tool'] },
          'modelResponseGuardMiddleware: model called undeclared tool(s): ghost_tool',
        ],
      ])
    } finally {
      warnSpy.mockRestore()
    }
  })

  it.each([
    {
      name: 'tool result messages',
      role: 'tool',
      expected: {
        role: 'tool',
        content: 'unused in these tests',
        tool_call_id: 'call-1',
      },
    },
    {
      name: 'the assistant message replayed on the next model call',
      role: 'assistant',
      expected: {
        role: 'assistant',
        content: '',
        tool_calls: [
          {
            id: 'call-1',
            type: 'function',
            function: { name: 'search', arguments: '{}' },
          },
        ],
      },
    },
  ])(
    'omits name from $name, since some upstream providers reject it',
    async ({ role, expected }) => {
      let callCount = 0
      let capturedMessage: unknown
      const model = buildStubModel((_url, init) => {
        callCount += 1
        const body = init?.body
        if (typeof body !== 'string') throw new Error('expected string body')
        const { messages, tools } = z
          .object({
            messages: z.array(z.record(z.string(), z.unknown())),
            tools: toolCallRequestSchema.shape.tools,
          })
          .parse(JSON.parse(body))
        if (callCount === 1) {
          return Promise.resolve(
            buildToolCallResponse('call-1', {
              name: 'search',
              arguments: '{}',
            }),
          )
        }
        capturedMessage = messages.find((message) => message['role'] === role)
        return Promise.resolve(
          buildToolCallResponse('call-2', {
            name: pickStructuredOutputToolName(tools),
            arguments: JSON.stringify({ status: 'completed', message: 'done' }),
          }),
        )
      })
      const deps = createStrategyAgentDeps(baseConfig)

      const agent = buildPhaseAgentUnderTest(deps, {
        model,
        tools: [buildFakeTool('search')],
        systemPrompt: 'you are a helpful bot',
      })
      const result = await agent.invoke({ messages: [new HumanMessage('hi')] })

      expect(result.structuredResponse).toEqual({
        status: 'completed',
        message: 'done',
      })
      expect(capturedMessage).toEqual(expected)
    },
  )

  it.each([
    {
      name: 'a 5xx response',
      streaming: false,
      failureResponse: () =>
        new Response(
          JSON.stringify({
            error: { message: 'temporary failure', type: 'server_error' },
          }),
          {
            status: 503,
            headers: { 'content-type': 'application/json' },
          },
        ),
    },
    {
      name: 'a statusless SSE error event',
      streaming: true,
      failureResponse: () =>
        buildPartialModelStreamResponse({ kind: 'sse-error' }),
    },
    {
      name: 'a stream connection closing',
      streaming: true,
      failureResponse: () =>
        buildPartialModelStreamResponse({
          kind: 'read-error',
          message: 'terminated',
        }),
    },
  ])(
    'retries after $name with the same input',
    async ({ failureResponse, streaming }) => {
      const requestBodies: string[] = []
      let callCount = 0
      const model = buildStubModel((_url, init) => {
        callCount += 1
        const body = getRequestBody(init)
        requestBodies.push(body)
        if (callCount === 1) return Promise.resolve(failureResponse())
        const response = streaming
          ? buildStructuredOutputStreamResponse(
              `call-${String(callCount)}`,
              body,
            )
          : buildStructuredOutputResponse(`call-${String(callCount)}`, body)
        return Promise.resolve(response)
      }, streaming)
      const deps = createStrategyAgentDeps(baseConfig)
      const agent = buildPhaseAgentUnderTest(deps, {
        model,
        tools: [],
        systemPrompt: 'you are a helpful bot',
      })

      const result = await agent.invoke({ messages: [new HumanMessage('hi')] })
      const firstRequestBody = requestBodies[0]

      expect(normalizeSuccessfulRetry(result, requestBodies)).toEqual({
        structuredResponse: { status: 'completed', message: 'done' },
        requestBodies: [firstRequestBody, firstRequestBody],
      })
    },
  )

  it('retries after a streamed message without a role', async () => {
    const requestBodies: string[] = []
    let callCount = 0
    const model = buildStubModel((_url, init) => {
      callCount += 1
      const body = getRequestBody(init)
      requestBodies.push(body)
      if (callCount === 1) {
        return Promise.resolve(buildRolelessModelStreamResponse('call-1'))
      }
      return Promise.resolve(
        buildStructuredOutputStreamResponse(`call-${String(callCount)}`, body),
      )
    }, true)
    const deps = createStrategyAgentDeps(baseConfig)
    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [],
      systemPrompt: 'you are a helpful bot',
    })

    const result = await agent.invoke({ messages: [new HumanMessage('hi')] })
    const firstRequestBody = requestBodies[0]

    expect(
      normalizeSuccessfulRetryWithCallCount(result, requestBodies, callCount),
    ).toEqual({
      structuredResponse: { status: 'completed', message: 'done' },
      requestBodies: [firstRequestBody, firstRequestBody],
      callCount: 2,
    })
  }, 15_000)

  it('fails with a dedicated error after two retries for streamed messages without a role', async () => {
    let callCount = 0
    const model = buildStubModel(() => {
      callCount += 1
      return Promise.resolve(
        buildRolelessModelStreamResponse(`call-${String(callCount)}`),
      )
    }, true)
    const deps = createStrategyAgentDeps(baseConfig)
    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [],
      systemPrompt: 'you are a helpful bot',
    })

    const outcome = await agent
      .invoke({ messages: [new HumanMessage('hi')] })
      .then(
        () => ({ status: 'resolved' as const, error: undefined }),
        (error: unknown) => ({ status: 'rejected' as const, error }),
      )

    expect(
      normalizeModelCallOutcome(callCount, outcome.status, outcome.error),
    ).toEqual({
      callCount: 3,
      status: 'rejected',
      errorName: 'NonAssistantModelResponseError',
      message:
        'nonAssistantModelResponseMiddleware: model returned a non-assistant message (type: generic)',
    })
  }, 15_000)

  it('does not retry after a non-transport TypeError while reading a stream', async () => {
    let callCount = 0
    const model = buildStubModel(() => {
      callCount += 1
      return Promise.resolve(
        buildPartialModelStreamResponse({
          kind: 'read-error',
          message: 'invalid model stream data',
        }),
      )
    }, true)
    const deps = createStrategyAgentDeps(baseConfig)
    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [],
      systemPrompt: 'you are a helpful bot',
    })
    const outcome = await agent
      .invoke({ messages: [new HumanMessage('hi')] })
      .then(
        () => 'resolved',
        () => 'rejected',
      )

    expect(normalizeAttemptOutcome(callCount, outcome)).toEqual({
      callCount: 1,
      outcome: 'rejected',
    })
  })

  it.each([
    {
      name: 'a fetch connection error',
      makeError: () => new TypeError('connection closed'),
      expectedLoggedError: {
        name: 'TypeError',
        message: 'connection closed',
      },
    },
    {
      name: 'a request timeout',
      makeError: () => new DOMException('request timed out', 'TimeoutError'),
      expectedLoggedError: {
        name: 'TimeoutError',
        message: 'Request timed out.',
      },
    },
  ])(
    'retries after $name and logs its cause',
    async ({ makeError, expectedLoggedError }) => {
      const requestBodies: string[] = []
      let callCount = 0
      const cause = makeError()
      const model = buildStubModel((_url, init) => {
        callCount += 1
        const body = getRequestBody(init)
        requestBodies.push(body)
        if (callCount === 1) return Promise.reject(cause)
        return Promise.resolve(
          buildStructuredOutputResponse(`call-${String(callCount)}`, body),
        )
      })
      const deps = createStrategyAgentDeps(baseConfig)
      const agent = buildPhaseAgentUnderTest(deps, {
        model,
        tools: [],
        systemPrompt: 'you are a helpful bot',
      })
      const warnSpy = vi
        .spyOn(logger, 'warn')
        .mockImplementation(() => undefined)

      try {
        const result = await agent.invoke({
          messages: [new HumanMessage('hi')],
        })
        const firstRequestBody = requestBodies[0]
        const retryWarnings = warnSpy.mock.calls
          .filter(
            ([, message]) =>
              message === 'model call failed with a retryable error',
          )
          .map(([fields]) => {
            const error = fields['err']
            return error instanceof Error
              ? { name: error.name, message: error.message }
              : { name: 'missing error', message: 'missing error' }
          })

        expect(
          normalizeSuccessfulRetryWithWarnings(
            result,
            requestBodies,
            retryWarnings,
          ),
        ).toEqual({
          structuredResponse: { status: 'completed', message: 'done' },
          requestBodies: [firstRequestBody, firstRequestBody],
          retryWarnings: [expectedLoggedError],
        })
      } finally {
        warnSpy.mockRestore()
      }
    },
  )

  it('stops after two retries when each model call returns a 5xx response', async () => {
    let callCount = 0
    const model = buildStubModel(() => {
      callCount += 1
      return Promise.resolve(
        new Response(
          JSON.stringify({
            error: { message: 'temporary failure', type: 'server_error' },
          }),
          { status: 503, headers: { 'content-type': 'application/json' } },
        ),
      )
    })
    const deps = createStrategyAgentDeps(baseConfig)
    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [],
      systemPrompt: 'you are a helpful bot',
    })
    const outcome = await agent
      .invoke({ messages: [new HumanMessage('hi')] })
      .then(
        () => 'resolved',
        () => 'rejected',
      )

    expect(normalizeAttemptOutcome(callCount, outcome)).toEqual({
      callCount: 3,
      outcome: 'rejected',
    })
  })

  it.each([{ status: 400 }, { status: 401 }, { status: 404 }, { status: 429 }])(
    'does not retry after an HTTP $status response',
    async ({ status }) => {
      let callCount = 0
      const model = buildStubModel(() => {
        callCount += 1
        return Promise.resolve(
          new Response(
            JSON.stringify({
              error: {
                message: 'request rejected',
                type: 'invalid_request_error',
              },
            }),
            {
              status,
              headers: { 'content-type': 'application/json' },
            },
          ),
        )
      })
      const deps = createStrategyAgentDeps(baseConfig)
      const agent = buildPhaseAgentUnderTest(deps, {
        model,
        tools: [],
        systemPrompt: 'you are a helpful bot',
      })
      const outcome = await agent
        .invoke({ messages: [new HumanMessage('hi')] })
        .then(
          () => 'resolved',
          () => 'rejected',
        )

      expect(normalizeAttemptOutcome(callCount, outcome)).toEqual({
        callCount: 1,
        outcome: 'rejected',
      })
    },
  )

  it('retries with a fresh signal after llmCallTimeoutMs elapses mid-stream', async () => {
    const capturedSignals: Array<AbortSignal | undefined> = []
    const requestBodies: string[] = []
    let callCount = 0
    const model = buildStubModel((_url, init) => {
      callCount += 1
      const body = getRequestBody(init)
      requestBodies.push(body)
      capturedSignals.push(init?.signal ?? undefined)
      if (callCount > 1) {
        return Promise.resolve(
          buildStructuredOutputResponse(`call-${String(callCount)}`, body),
        )
      }
      // ストリームが流れ続けて resolve/reject しない応答を模す。signal が
      // 実際に fetch まで届いて abort されない限り、この Promise は解決しない。
      return new Promise((_resolve, reject) => {
        init?.signal?.addEventListener('abort', () => {
          reject(new Error('aborted'))
        })
      })
    })
    const deps = createStrategyAgentDeps({
      ...baseConfig,
      llmCallTimeoutMs: 10,
    })

    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [],
      systemPrompt: 'you are a helpful bot',
    })

    const result = await agent.invoke({ messages: [new HumanMessage('hi')] })
    const firstRequestBody = requestBodies[0]

    expect(normalizeTimedRetry(result, requestBodies, capturedSignals)).toEqual(
      {
        structuredResponse: { status: 'completed', message: 'done' },
        requestBodies: [firstRequestBody, firstRequestBody],
        signalsAborted: [true, false],
        signalsAreDistinct: true,
      },
    )
  })

  it('aborts the underlying HTTP request when deadlineSignal is aborted mid-stream', async () => {
    const controller = new AbortController()
    let capturedSignal: AbortSignal | undefined
    let callCount = 0
    const model = buildStubModel((_url, init) => {
      callCount += 1
      capturedSignal = init?.signal ?? undefined
      // 実リクエストが飛んだ後に deadline 超過を模して abort する。
      setTimeout(() => {
        controller.abort()
      }, 10)
      // ストリームが流れ続けて resolve/reject しない応答を模す。signal が
      // 実際に fetch まで届いて abort されない限り、この Promise は解決しない。
      return new Promise((_resolve, reject) => {
        init?.signal?.addEventListener('abort', () => {
          reject(new Error('aborted'))
        })
      })
    })
    const deps = createStrategyAgentDeps(baseConfig)

    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [],
      systemPrompt: 'you are a helpful bot',
      deadlineSignal: controller.signal,
    })

    const warnSpy = vi.spyOn(logger, 'warn').mockImplementation(() => undefined)
    try {
      const outcome = await agent
        .invoke({ messages: [new HumanMessage('hi')] })
        .then(
          () => 'resolved',
          (error: unknown) =>
            error instanceof Error
              ? `${error.name}: ${error.message}`
              : String(error),
        )

      expect(
        normalizeDeadlineOutcome(
          callCount,
          outcome,
          capturedSignal,
          warnSpy.mock.calls,
        ),
      ).toEqual({
        callCount: 1,
        outcome:
          'Error: deadlineMiddleware: aborted model call after strategy task deadline exceeded',
        signalAborted: true,
        warnCalls: [
          [
            {},
            'deadlineMiddleware: aborted model call after strategy task deadline exceeded',
          ],
        ],
      })
    } finally {
      warnSpy.mockRestore()
    }
  })

  it('keeps the last streamed messages when a deadline aborts a later model call', async () => {
    const controller = new AbortController()
    let callCount = 0
    let markSecondCallStarted = (): void => undefined
    const secondCallStarted = new Promise<void>((resolve) => {
      markSecondCallStarted = () => {
        resolve()
      }
    })
    const model = buildStubModel((_url, init) => {
      callCount += 1
      if (callCount === 1) {
        return Promise.resolve(
          buildToolCallResponse('stream-search-call', {
            name: 'search',
            arguments: '{}',
          }),
        )
      }
      markSecondCallStarted()
      return new Promise((_resolve, reject) => {
        const signal = init?.signal
        if (signal == null) {
          reject(new Error('expected the model request to receive a signal'))
          return
        }
        const rejectOnAbort = (): void => {
          reject(new Error('aborted'))
        }
        if (signal.aborted) {
          rejectOnAbort()
          return
        }
        signal.addEventListener('abort', rejectOnAbort, { once: true })
      })
    })
    const deps = createStrategyAgentDeps(baseConfig)
    const searchTool = new DynamicStructuredTool({
      name: 'search',
      description: 'Return synthetic search evidence.',
      schema: z.object({}),
      func: () => Promise.resolve('Collected synthetic evidence.'),
    })
    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [searchTool],
      systemPrompt: 'test system prompt',
      deadlineSignal: controller.signal,
      captureMessagesOnAbort: true,
    })
    const resultPromise = agent.invoke({
      messages: [new HumanMessage('Investigate the assigned question.')],
    })
    await secondCallStarted
    controller.abort()
    const result = await resultPromise
    const streamedMessages = result.messages?.map((message) => {
      if (message instanceof AIMessage) {
        return {
          role: 'assistant',
          content: message.text,
          toolCalls: (message.tool_calls ?? []).map((toolCall) => ({
            id: toolCall.id,
            name: toolCall.name,
            args: toolCall.args,
          })),
        }
      }
      if (message instanceof ToolMessage) {
        return {
          role: 'tool',
          toolCallId: message.tool_call_id,
          content: message.text,
        }
      }
      return { role: message.type, content: message.text }
    })
    const actual = Array.of<unknown>(callCount, streamedMessages)

    expect(actual).toEqual([
      2,
      [
        { role: 'human', content: 'Investigate the assigned question.' },
        {
          role: 'assistant',
          content: '',
          toolCalls: [
            {
              id: 'stream-search-call',
              name: 'search',
              args: {},
            },
          ],
        },
        {
          role: 'tool',
          toolCallId: 'stream-search-call',
          content: 'Collected synthetic evidence.',
        },
      ],
    ])
  })

  it('aborts a running tool when agentSignal aborts the graph', async () => {
    const controller = new AbortController()
    let markToolStarted = (): void => undefined
    const toolStarted = new Promise<void>((resolve) => {
      markToolStarted = () => {
        resolve()
      }
    })
    let toolSignal: AbortSignal | undefined
    let toolAbortObserved = false
    const model = buildStubModel(() =>
      Promise.resolve(
        buildToolCallResponse('active-search-call', {
          name: 'search',
          arguments: '{}',
        }),
      ),
    )
    const searchTool = new DynamicStructuredTool({
      name: 'search',
      description: 'Return synthetic search evidence.',
      schema: z.object({}),
      func: (_input, _runManager, config) => {
        const signal = config?.signal
        toolSignal = signal
        markToolStarted()
        if (signal === undefined) {
          return Promise.reject(new Error('tool signal is missing'))
        }
        return new Promise((resolve) => {
          const onAbort = (): void => {
            toolAbortObserved = true
            resolve('tool cancelled')
          }
          if (signal.aborted) {
            onAbort()
            return
          }
          signal.addEventListener('abort', onAbort, { once: true })
        })
      },
    })
    const agent = buildPhaseAgentUnderTest(
      createStrategyAgentDeps(baseConfig),
      {
        model,
        tools: [searchTool],
        systemPrompt: 'test system prompt',
        agentSignal: controller.signal,
      },
    )
    const resultPromise = agent
      .invoke({
        messages: [new HumanMessage('Investigate the assigned question.')],
      })
      .then(
        () => 'completed' as const,
        () => 'rejected' as const,
      )

    await toolStarted
    controller.abort()
    const result = await resultPromise

    const actual = Array.of<unknown>(
      toolSignal !== undefined,
      toolAbortObserved,
      result,
    )

    expect(actual).toEqual([true, true, 'rejected'])
  })

  it('reports a phase timeout and does not retry the aborted model call', async () => {
    const phaseTimeoutController = new AbortController()
    let capturedSignal: AbortSignal | undefined
    let callCount = 0
    const model = buildStubModel((_url, init) => {
      callCount += 1
      capturedSignal = init?.signal ?? undefined
      setTimeout(() => {
        phaseTimeoutController.abort()
      }, 10)
      return new Promise((_resolve, reject) => {
        init?.signal?.addEventListener('abort', () => {
          reject(new Error('aborted'))
        })
      })
    })
    const deps = createStrategyAgentDeps(baseConfig)
    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [],
      systemPrompt: 'you are a helpful bot',
      deadlineSignal: AbortSignal.any([phaseTimeoutController.signal]),
      phaseTimeout: {
        signal: phaseTimeoutController.signal,
        phaseKey: 'sample-phase',
        timeoutMinutes: 1,
      },
    })

    const outcome = await agent
      .invoke({ messages: [new HumanMessage('hi')] })
      .then(
        () => 'resolved',
        (error: unknown) =>
          error instanceof Error
            ? `${error.name}: ${error.message}`
            : String(error),
      )

    const actual = Array.of<unknown>(
      callCount,
      outcome,
      capturedSignal?.aborted ?? false,
    )
    expect(actual).toEqual([
      1,
      'Error: フェーズ sample-phase が timeout (1 分) を超過',
      true,
    ])
  })

  it('aborts the model call once distinct tool call indices exceed MAX_TOOL_CALLS_PER_MODEL_CALL, even mid-stream', async () => {
    const encoder = new TextEncoder()
    // OpenAI chat completions のストリーミング delta。1 chunk につき
    // 新しい index の tool_call_chunk を 1 件ずつ流す。
    const toolCallDeltaChunk = (index: number): Uint8Array =>
      encoder.encode(
        `data: ${JSON.stringify({
          id: 'call-1',
          model: 'example-model-test-stream',
          choices: [
            {
              index: 0,
              finish_reason: null,
              delta: {
                role: 'assistant',
                tool_calls: [
                  {
                    index,
                    id: `call-${String(index)}`,
                    type: 'function',
                    function: { name: 'search', arguments: '{}' },
                  },
                ],
              },
            },
          ],
        })}\n\n`,
      )

    const model = new ChatOpenAI({
      apiKey: 'test-key',
      model: 'example-model-test-stream',
      maxRetries: 0,
      streaming: true,
      configuration: {
        baseURL: 'http://localhost',
        fetch: (_url, init) => {
          const signal = init?.signal
          const stream = new ReadableStream<Uint8Array>({
            async start(controller) {
              const onAbort = (): void => {
                controller.error(new Error('tool call cap test: aborted'))
              }
              signal?.addEventListener('abort', onAbort)
              // 打ち切りしきい値を大きく超える件数を用意し、最後まで
              // 送り切る前に実際に打ち切られることを検証する。
              const totalToolCalls = MAX_TOOL_CALLS_PER_MODEL_CALL * 4
              for (let index = 0; index < totalToolCalls; index += 1) {
                if (signal?.aborted === true) return
                controller.enqueue(toolCallDeltaChunk(index))
                // handleLLMNewToken の非同期キューを消化させるため、タイマー境界を挟む。
                await new Promise((resolve) => setTimeout(resolve, 0))
              }
              signal?.removeEventListener('abort', onAbort)
              controller.enqueue(encoder.encode('data: [DONE]\n\n'))
              controller.close()
            },
          })
          return Promise.resolve(
            new Response(stream, {
              status: 200,
              headers: { 'content-type': 'text/event-stream' },
            }),
          )
        },
      },
    })
    const deps = createStrategyAgentDeps(baseConfig)

    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [buildFakeTool('search')],
      systemPrompt: 'you are a helpful bot',
    })

    const warnSpy = vi.spyOn(logger, 'warn').mockImplementation(() => undefined)
    try {
      await expect(
        agent.invoke({ messages: [new HumanMessage('hi')] }),
      ).rejects.toThrow()

      expect(warnSpy.mock.calls).toEqual([
        [
          {
            toolCallCountsByName: { search: MAX_TOOL_CALLS_PER_MODEL_CALL + 1 },
          },
          `toolCallCapMiddleware: aborted model call after exceeding ${String(MAX_TOOL_CALLS_PER_MODEL_CALL)} tool call(s) in a single response (search: ${String(MAX_TOOL_CALLS_PER_MODEL_CALL + 1)})`,
        ],
      ])
    } finally {
      warnSpy.mockRestore()
    }
  })

  it('breaks down the abort message by tool name when multiple tools are called', async () => {
    const encoder = new TextEncoder()
    const toolNames = ['search', 'notes'] as const
    // OpenAI chat completions のストリーミング delta。1 chunk につき
    // 新しい index の tool_call_chunk を 1 件ずつ、tool 名を交互に流す。
    const toolCallDeltaChunk = (index: number): Uint8Array =>
      encoder.encode(
        `data: ${JSON.stringify({
          id: 'call-1',
          model: 'example-model-test-stream',
          choices: [
            {
              index: 0,
              finish_reason: null,
              delta: {
                role: 'assistant',
                tool_calls: [
                  {
                    index,
                    id: `call-${String(index)}`,
                    type: 'function',
                    function: {
                      name: toolNames[index % toolNames.length],
                      arguments: '{}',
                    },
                  },
                ],
              },
            },
          ],
        })}\n\n`,
      )

    const model = new ChatOpenAI({
      apiKey: 'test-key',
      model: 'example-model-test-stream',
      maxRetries: 0,
      streaming: true,
      configuration: {
        baseURL: 'http://localhost',
        fetch: (_url, init) => {
          const signal = init?.signal
          const stream = new ReadableStream<Uint8Array>({
            async start(controller) {
              const onAbort = (): void => {
                controller.error(new Error('tool call cap test: aborted'))
              }
              signal?.addEventListener('abort', onAbort)
              const totalToolCalls = MAX_TOOL_CALLS_PER_MODEL_CALL * 4
              for (let index = 0; index < totalToolCalls; index += 1) {
                if (signal?.aborted === true) return
                controller.enqueue(toolCallDeltaChunk(index))
                // handleLLMNewToken の非同期キューを消化させるため、タイマー境界を挟む。
                await new Promise((resolve) => setTimeout(resolve, 0))
              }
              signal?.removeEventListener('abort', onAbort)
              controller.enqueue(encoder.encode('data: [DONE]\n\n'))
              controller.close()
            },
          })
          return Promise.resolve(
            new Response(stream, {
              status: 200,
              headers: { 'content-type': 'text/event-stream' },
            }),
          )
        },
      },
    })
    const deps = createStrategyAgentDeps(baseConfig)

    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [buildFakeTool('search'), buildFakeTool('notes')],
      systemPrompt: 'you are a helpful bot',
    })

    const warnSpy = vi.spyOn(logger, 'warn').mockImplementation(() => undefined)
    try {
      await expect(
        agent.invoke({ messages: [new HumanMessage('hi')] }),
      ).rejects.toThrow()

      // index 0..50 (計 51 件) を search/notes 交互に割り当てるため
      // search が 26 件、notes が 25 件になり、件数降順で並ぶ。
      expect(warnSpy.mock.calls).toEqual([
        [
          { toolCallCountsByName: { search: 26, notes: 25 } },
          `toolCallCapMiddleware: aborted model call after exceeding ${String(MAX_TOOL_CALLS_PER_MODEL_CALL)} tool call(s) in a single response (search: 26, notes: 25)`,
        ],
      ])
    } finally {
      warnSpy.mockRestore()
    }
  })

  it('completes normally when a response has exactly MAX_TOOL_CALLS_PER_MODEL_CALL distinct tool call indices', async () => {
    const encoder = new TextEncoder()
    const buildToolCallStream = (
      toolCalls: ReadonlyArray<{
        index: number
        id: string
        name: string
        arguments: string
      }>,
    ): ReadableStream<Uint8Array> =>
      new ReadableStream({
        async start(controller) {
          for (const toolCall of toolCalls) {
            controller.enqueue(
              encoder.encode(
                `data: ${JSON.stringify({
                  id: 'call-1',
                  model: 'example-model-test-stream',
                  choices: [
                    {
                      index: 0,
                      finish_reason: null,
                      delta: {
                        role: 'assistant',
                        tool_calls: [
                          {
                            index: toolCall.index,
                            id: toolCall.id,
                            type: 'function',
                            function: {
                              name: toolCall.name,
                              arguments: toolCall.arguments,
                            },
                          },
                        ],
                      },
                    },
                  ],
                })}\n\n`,
              ),
            )
            // handleLLMNewToken の非同期キューを消化させるため、タイマー境界を挟む。
            await new Promise((resolve) => setTimeout(resolve, 0))
          }
          controller.enqueue(
            encoder.encode(
              `data: ${JSON.stringify({
                id: 'call-1',
                model: 'example-model-test-stream',
                choices: [{ index: 0, finish_reason: 'tool_calls', delta: {} }],
              })}\n\n`,
            ),
          )
          controller.enqueue(encoder.encode('data: [DONE]\n\n'))
          controller.close()
        },
      })

    let callCount = 0
    const model = new ChatOpenAI({
      apiKey: 'test-key',
      model: 'example-model-test-stream',
      maxRetries: 0,
      streaming: true,
      configuration: {
        baseURL: 'http://localhost',
        fetch: (_url, init) => {
          callCount += 1
          const body = init?.body
          if (typeof body !== 'string') throw new Error('expected string body')

          if (callCount === 1) {
            const toolCalls = Array.from(
              { length: MAX_TOOL_CALLS_PER_MODEL_CALL },
              (_, index) => ({
                index,
                id: `call-${String(index)}`,
                name: 'search',
                arguments: '{}',
              }),
            )
            return Promise.resolve(
              new Response(buildToolCallStream(toolCalls), {
                status: 200,
                headers: { 'content-type': 'text/event-stream' },
              }),
            )
          }

          const { tools } = toolCallRequestSchema.parse(JSON.parse(body))
          return Promise.resolve(
            new Response(
              buildToolCallStream([
                {
                  index: 0,
                  id: 'call-final',
                  name: pickStructuredOutputToolName(tools),
                  arguments: JSON.stringify({
                    status: 'completed',
                    message: 'done',
                  }),
                },
              ]),
              {
                status: 200,
                headers: { 'content-type': 'text/event-stream' },
              },
            ),
          )
        },
      },
    })
    const deps = createStrategyAgentDeps(baseConfig)

    const agent = buildPhaseAgentUnderTest(deps, {
      model,
      tools: [buildFakeTool('search')],
      systemPrompt: 'you are a helpful bot',
    })

    const warnSpy = vi.spyOn(logger, 'warn').mockImplementation(() => undefined)
    try {
      const result = await agent.invoke({ messages: [new HumanMessage('hi')] })

      expect(result.structuredResponse).toEqual({
        status: 'completed',
        message: 'done',
      })
      expect(warnSpy).not.toHaveBeenCalled()
    } finally {
      warnSpy.mockRestore()
    }
  })
})
