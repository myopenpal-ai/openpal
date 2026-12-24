import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import {
  ALERT_LABEL,
  MONITORS,
  buildFailureExcerpt,
  issueMarker,
  notify,
} from './notify-workflow-failure.mjs'

const ROOT = process.cwd()
const FEED = '.github/workflows/feed-health.yml'
const ENGINE = '.github/workflows/engine-update.yml'

class FakeApi {
  constructor({ runs = [], jobs = {}, annotations = [] } = {}) {
    this.runs = new Map(runs.map((run) => [run.id, structuredClone(run)]))
    this.jobs = jobs
    this.annotations = annotations
    this.issues = []
    this.comments = new Map()
    this.nextIssue = 100
    this.calls = []
    this.failCloseOnce = false
  }

  addRun(run) {
    this.runs.set(run.id, structuredClone(run))
  }

  async getRun(runId) {
    const run = this.runs.get(runId)
    if (!run) throw new Error(`missing run ${runId}`)
    return structuredClone(run)
  }

  async listWorkflowRuns(workflowId, { event, branch }) {
    return [...this.runs.values()].filter(
      (run) => run.workflow_id === workflowId && run.event === event && run.head_branch === branch,
    )
  }

  async listRunJobs(runId) {
    return structuredClone(this.jobs[runId] || [])
  }

  async listJobAnnotations(jobId) {
    return structuredClone(this.annotations[jobId] || [])
  }

  async listOpenAlertIssues(label) {
    return this.issues.filter((issue) => issue.state === 'open' && issue.labels.includes(label))
  }

  async listIssueComments(number) {
    return structuredClone(this.comments.get(number) || [])
  }

  async createIssue({ title, body, labels }) {
    const issue = {
      number: this.nextIssue++,
      title,
      body,
      labels: [...labels],
      state: 'open',
      state_reason: null,
    }
    this.issues.push(issue)
    this.comments.set(issue.number, [])
    this.calls.push(['createIssue', issue.number])
    return issue
  }

  async updateIssue(number, { body }) {
    const issue = this.issues.find((item) => item.number === number)
    issue.body = body
    this.calls.push(['updateIssue', number])
    return issue
  }

  async createComment(number, body) {
    const comments = this.comments.get(number) || []
    comments.push({ body })
    this.comments.set(number, comments)
    this.calls.push(['createComment', number])
    return { body }
  }

  async closeIssue(number, stateReason) {
    if (this.failCloseOnce) {
      this.failCloseOnce = false
      throw new Error('simulated close failure')
    }
    const issue = this.issues.find((item) => item.number === number)
    issue.state = 'closed'
    issue.state_reason = stateReason
    this.calls.push(['closeIssue', number])
    return issue
  }
}

function makeRun(overrides = {}) {
  const id = overrides.id ?? 1
  return {
    id,
    workflow_id: 10,
    path: FEED,
    event: 'schedule',
    head_branch: 'main',
    status: 'completed',
    conclusion: 'failure',
    run_number: id,
    run_attempt: 1,
    created_at: '2026-12-20T03:23:00Z',
    run_started_at: '2026-12-20T03:23:02Z',
    html_url: `https://github.com/myopenpal-ai/openpal/actions/runs/${id}`,
    ...overrides,
  }
}

function failureJobs(id = 1) {
  return {
    [id]: [
      {
        id: 501,
        name: 'check update feeds',
        conclusion: 'failure',
        steps: [
          { name: 'App feed', conclusion: 'failure' },
          { name: 'Summarize', conclusion: 'skipped' },
        ],
      },
    ],
  }
}

test('a simulated schedule failure opens one detailed alert issue', async () => {
  const api = new FakeApi({
    runs: [makeRun()],
    jobs: failureJobs(),
    annotations: {
      501: [{ annotation_level: 'failure', message: 'app update feed is DOWN or unusable' }],
    },
  })

  const result = await notify({ api, runId: 1 })

  assert.equal(result.action, 'created')
  assert.equal(api.issues.length, 1)
  const [issue] = api.issues
  assert.equal(issue.title, 'CI failure: feed-health')
  assert.deepEqual(issue.labels, [ALERT_LABEL])
  assert.match(issue.body, /feed-health/)
  assert.match(issue.body, /Trigger: `schedule`/)
  assert.match(issue.body, /2026-12-20 03:23:02 UTC/)
  assert.match(issue.body, /actions\/runs\/1/)
  assert.match(issue.body, /app update feed is DOWN or unusable/)
  assert.match(issue.body, /failed step: App feed/)
  assert.ok(issue.body.includes(issueMarker(FEED)))
  assert.equal(api.comments.get(issue.number).length, 0)
})

test('repeated failures update the same issue and a notifier rerun is idempotent', async () => {
  const api = new FakeApi({ runs: [makeRun({ id: 1 })], jobs: failureJobs(1) })
  await notify({ api, runId: 1 })

  api.addRun(makeRun({ id: 2, run_number: 2, created_at: '2026-12-21T03:23:00Z' }))
  api.jobs[2] = [
    {
      id: 502,
      name: 'check update feeds',
      conclusion: 'failure',
      steps: [{ name: 'Engine feed', conclusion: 'failure' }],
    },
  ]
  const updated = await notify({ api, runId: 2 })
  assert.equal(updated.action, 'updated')
  assert.equal(api.issues.length, 1)
  const issue = api.issues[0]
  assert.match(issue.body, /actions\/runs\/2/)
  assert.match(issue.body, /failed step: Engine feed/)
  assert.equal(api.comments.get(issue.number).length, 1)
  assert.match(api.comments.get(issue.number)[0].body, /Failure — run #2, attempt 1/)

  const before = api.calls.length
  const rerun = await notify({ api, runId: 2 })
  assert.equal(rerun.action, 'unchanged')
  assert.equal(api.issues.length, 1)
  assert.equal(api.comments.get(issue.number).length, 1)
  assert.equal(api.calls.length, before)
})

test('a later success comments and closes the issue, keeping the label', async () => {
  const api = new FakeApi({ runs: [makeRun({ id: 1 })], jobs: failureJobs(1) })
  await notify({ api, runId: 1 })

  api.addRun(
    makeRun({
      id: 2,
      run_number: 2,
      conclusion: 'success',
      created_at: '2026-12-22T03:23:00Z',
    }),
  )
  const result = await notify({ api, runId: 2 })

  assert.equal(result.action, 'recovered')
  const issue = api.issues[0]
  assert.equal(issue.state, 'closed')
  assert.equal(issue.state_reason, 'completed')
  assert.deepEqual(issue.labels, [ALERT_LABEL])
  const comments = api.comments.get(issue.number)
  assert.equal(comments.length, 1)
  assert.match(comments[0].body, /Recovered — run #2, attempt 1/)
  assert.match(comments[0].body, /actions\/runs\/2/)

  const rerun = await notify({ api, runId: 2 })
  assert.equal(rerun.action, 'none')
  assert.equal(api.comments.get(issue.number).length, 1)
})

test('a failed close is repaired without duplicating the recovery comment', async () => {
  const api = new FakeApi({ runs: [makeRun({ id: 1 })], jobs: failureJobs(1) })
  await notify({ api, runId: 1 })
  api.addRun(makeRun({ id: 2, run_number: 2, conclusion: 'success' }))
  api.failCloseOnce = true

  await assert.rejects(() => notify({ api, runId: 2 }), /simulated close failure/)
  assert.equal(api.issues[0].state, 'open')
  assert.equal(api.comments.get(api.issues[0].number).length, 1)

  await notify({ api, runId: 2 })
  assert.equal(api.issues[0].state, 'closed')
  assert.equal(api.comments.get(api.issues[0].number).length, 1)
})

test('manual dispatch and non-success conclusions never create an issue', async () => {
  const manual = new FakeApi({ runs: [makeRun({ id: 1, event: 'workflow_dispatch' })] })
  assert.equal((await notify({ api: manual, runId: 1 })).reason, 'ignored-event')
  assert.equal(manual.issues.length, 0)

  const cancelled = new FakeApi({ runs: [makeRun({ id: 2, conclusion: 'cancelled' })] })
  assert.equal((await notify({ api: cancelled, runId: 2 })).reason, 'neutral-conclusion')
  assert.equal(cancelled.issues.length, 0)

  const skipped = new FakeApi({ runs: [makeRun({ id: 3, conclusion: 'skipped' })] })
  assert.equal((await notify({ api: skipped, runId: 3 })).reason, 'neutral-conclusion')
  assert.equal(skipped.issues.length, 0)
})

test('a manual success does not close an alert raised by the schedule', async () => {
  const api = new FakeApi({ runs: [makeRun({ id: 1 })], jobs: failureJobs(1) })
  await notify({ api, runId: 1 })
  api.addRun(makeRun({ id: 2, run_number: 2, event: 'workflow_dispatch', conclusion: 'success' }))

  assert.equal((await notify({ api, runId: 2 })).reason, 'ignored-event')
  assert.equal(api.issues[0].state, 'open')
})

test('publish-update-feeds is monitored despite being dispatch-only', async () => {
  const api = new FakeApi({
    runs: [
      makeRun({
        id: 1,
        workflow_id: 30,
        path: '.github/workflows/publish-update-feeds.yml',
        event: 'workflow_dispatch',
      }),
    ],
  })
  const result = await notify({ api, runId: 1 })
  assert.equal(result.action, 'created')
  assert.equal(api.issues[0].title, 'CI failure: publish-update-feeds')
})

test('an older failure finishing after a newer success is ignored', async () => {
  const api = new FakeApi({
    runs: [
      makeRun({ id: 1, run_number: 1, created_at: '2026-12-20T03:23:00Z' }),
      makeRun({
        id: 2,
        run_number: 2,
        conclusion: 'success',
        created_at: '2026-12-21T03:23:00Z',
      }),
    ],
  })
  const result = await notify({ api, runId: 1 })
  assert.equal(result.reason, 'older-run')
  assert.equal(api.issues.length, 0)
})

test('an older run waits while its newer replacement is still in flight', async () => {
  const api = new FakeApi({
    runs: [
      makeRun({ id: 1 }),
      makeRun({ id: 2, run_number: 2, status: 'in_progress', conclusion: null }),
    ],
  })
  assert.equal((await notify({ api, runId: 1 })).reason, 'older-run')
  assert.equal(api.issues.length, 0)

  api.addRun(makeRun({ id: 2, run_number: 2, status: 'completed', conclusion: 'failure' }))
  assert.equal((await notify({ api, runId: 2 })).action, 'created')
  assert.equal(api.issues.length, 1)
})

test('concurrent failures of different workflows keep independent issues', async () => {
  const api = new FakeApi({
    runs: [
      makeRun({ id: 1, workflow_id: 10, path: FEED }),
      makeRun({ id: 2, workflow_id: 11, path: ENGINE }),
    ],
  })
  await Promise.all([notify({ api, runId: 1 }), notify({ api, runId: 2 })])
  assert.equal(api.issues.length, 2)
  assert.deepEqual(api.issues.map((issue) => issue.title).sort(), [
    'CI failure: engine-update',
    'CI failure: feed-health',
  ])
})

test('missing jobs use the fallback and annotations cannot break the markdown fence', async () => {
  const fallback = new FakeApi({ runs: [makeRun({ id: 1 })] })
  await notify({ api: fallback, runId: 1 })
  assert.match(fallback.issues[0].body, /No failed job metadata was available/)

  const hostile = new FakeApi({
    runs: [makeRun({ id: 2 })],
    jobs: failureJobs(2),
    annotations: {
      501: [
        {
          annotation_level: 'failure',
          message: 'boom ``` \n<!-- injected --> [link](https://example.invalid)',
        },
      ],
    },
  })
  const excerpt = await buildFailureExcerpt(hostile, makeRun({ id: 2 }))
  assert.match(excerpt, /````text/)
  assert.match(excerpt, /boom ``` <!-- injected -->/)
  assert.doesNotMatch(excerpt, /\nboom/)
})

test('the workflow trigger list and monitor table cannot drift', () => {
  const notifierPath = join(ROOT, '.github/workflows/workflow-failure-alerts.yml')
  const notifier = readFileSync(notifierPath, 'utf8')
  const triggerSection = notifier.slice(notifier.indexOf('on:'), notifier.indexOf('permissions:'))
  const triggered = [...triggerSection.matchAll(/^\s+- ([A-Za-z0-9_-]+)\s*$/gm)].map((m) => m[1])
  const configured = Object.values(MONITORS).map((monitor) => monitor.name)
  assert.deepEqual([...triggered].sort(), [...configured].sort())

  for (const [path, monitor] of Object.entries(MONITORS)) {
    const yaml = readFileSync(join(ROOT, path), 'utf8')
    const name = yaml.match(/^name:\s*([A-Za-z0-9_-]+)\s*$/m)?.[1]
    assert.equal(name, monitor.name, `${path}: display name drifted`)
    if (monitor.events.includes('schedule')) assert.match(yaml, /^  schedule:/m, `${path}: no schedule`)
    if (monitor.events.includes('push')) assert.match(yaml, /^  push:/m, `${path}: no push`)
    if (monitor.events.includes('workflow_dispatch')) {
      assert.match(yaml, /^  workflow_dispatch:/m, `${path}: no workflow_dispatch`)
    }
  }
})

test('the notifier keeps writes scoped to issues and holds no release credentials', () => {
  const notifier = readFileSync(join(ROOT, '.github/workflows/workflow-failure-alerts.yml'), 'utf8')
  assert.match(notifier, /^      issues: write$/m)
  assert.match(notifier, /^      actions: read$/m)
  assert.match(notifier, /^      checks: read$/m)
  assert.match(notifier, /group: workflow-failure-alerts-\$\{\{ github\.event\.workflow_run\.workflow_id \}\}/)
  assert.match(notifier, /cancel-in-progress: false/)
  assert.doesNotMatch(notifier, /contents: write|pull-requests: write|packages: write/)
  assert.doesNotMatch(notifier, /environment:|secrets\./)
})
