#!/usr/bin/env node
// Turn failed scheduled / release-adjacent workflow runs into one tracking
// issue per workflow (issue #228). Runs from workflow-failure-alerts.yml via
// workflow_run, so it cannot block or change the monitored workflow.
//
// The rules live here, not in YAML expressions, so the same code is covered by
// notify-workflow-failure.test.mjs:
//   - only the triggers in MONITORS participate (manual dispatches are ignored
//     everywhere except publish-update-feeds, whose only trigger is dispatch);
//   - only the newest relevant run/attempt may change state, so a stale
//     completion cannot reopen an issue after a newer success;
//   - an open issue is found by its exact body marker, not issue search;
//   - event markers make a notifier rerun idempotent;
//   - success comments and closes; cancellations and skipped runs do nothing.

import { readFile } from 'node:fs/promises'
import { pathToFileURL } from 'node:url'

export const ALERT_LABEL = 'ci-alert'

// Keyed by workflow file path: stable across display-name changes, and the
// workflow_run payload carries it as `path`. `name` is the display name used
// in the workflow_run trigger list (the contract test checks they agree).
export const MONITORS = Object.freeze({
  '.github/workflows/feed-health.yml': { name: 'feed-health', events: ['schedule'] },
  '.github/workflows/engine-update.yml': { name: 'engine-update', events: ['schedule'] },
  '.github/workflows/portable.yml': { name: 'portable', events: ['schedule'] },
  '.github/workflows/dependabot-automerge.yml': { name: 'dependabot-automerge', events: ['schedule'] },
  '.github/workflows/rolling.yml': { name: 'rolling-nightly', events: ['push'] },
  // publish-update-feeds is workflow_dispatch-only. Excluding manual runs
  // everywhere else is deliberate; excluding it here would leave the workflow
  // permanently unmonitored.
  '.github/workflows/publish-update-feeds.yml': {
    name: 'publish-update-feeds',
    events: ['workflow_dispatch'],
  },
})

const FAILURE_CONCLUSIONS = new Set(['failure', 'timed_out', 'startup_failure'])
const MAX_ANNOTATIONS = 4
const MAX_FAILED_JOBS = 3
const MAX_EXCERPT_CHARS = 1800

export const issueMarker = (key) => `<!-- openpal-ci-alert:${key} -->`
const createdMarker = (token) => `<!-- openpal-ci-alert-created:${token} -->`
const latestMarker = (token) => `<!-- openpal-ci-alert-latest:${token} -->`
const failureCommentMarker = (token) => `<!-- openpal-ci-alert-comment:${token} -->`
const recoveryCommentMarker = (token) => `<!-- openpal-ci-alert-recovery:${token} -->`
const CREATED_RE = /<!-- openpal-ci-alert-created:([^\s>]+) -->/

const eventToken = (run) => `${run.id}:${runAttempt(run)}`
const runAttempt = (run) => run.run_attempt ?? 1

function normalizePath(path) {
  return String(path || '').replace(/^\/+/, '')
}

function formatTime(value) {
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return String(value || 'unknown')
  return `${date.toISOString().replace('T', ' ').replace(/\.\d{3}Z$/, '')} UTC`
}

function compareRuns(a, b) {
  const number = (a.run_number ?? 0) - (b.run_number ?? 0)
  if (number !== 0) return number
  const attempt = runAttempt(a) - runAttempt(b)
  if (attempt !== 0) return attempt
  return String(a.created_at || '').localeCompare(String(b.created_at || ''))
}

// Only the newest run of an allowed event, and its newest attempt, may change
// alert state. Returns false for an older failure that finished after a newer
// success, and for an older attempt whose rerun is still in flight.
export async function isAuthoritativeRun(api, run, config) {
  const candidates = []
  for (const event of config.events) {
    const runs = await api.listWorkflowRuns(run.workflow_id, { event, branch: 'main' })
    for (const candidate of runs) {
      if (candidate.id) candidates.push(candidate)
    }
  }
  if (candidates.length === 0) return true

  candidates.sort(compareRuns)
  const newest = candidates[candidates.length - 1]

  if (newest.id === run.id) {
    // An API list that lags behind the event may report the previous attempt
    // of the same run; that is older, so the incoming attempt is authoritative.
    return runAttempt(newest) <= runAttempt(run)
  }
  return compareRuns(newest, run) <= 0
}

function stripControl(text) {
  // Remove ANSI escapes and collapse all whitespace so an excerpt stays one
  // safe line inside a code fence.
  return String(text || '')
    .replace(/\x1b\[[0-9;]*[A-Za-z]/g, '')
    .replace(/[\r\n\t]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
}

function truncate(text, max) {
  const value = stripControl(text)
  return value.length > max ? `${value.slice(0, max - 1)}…` : value
}

function codeFence(text) {
  const runs = String(text).match(/`+/g) || []
  const longest = runs.reduce((max, value) => Math.max(max, value.length), 0)
  return '`'.repeat(Math.max(3, longest + 1))
}

function fencedBlock(text) {
  const fence = codeFence(text)
  return `${fence}text\n${text}\n${fence}`
}

function isFailedConclusion(conclusion) {
  return FAILURE_CONCLUSIONS.has(conclusion)
}

export async function buildFailureExcerpt(api, run) {
  let jobs = []
  try {
    jobs = await api.listRunJobs(run.id)
  } catch {
    jobs = []
  }

  const failedJobs = jobs.filter((job) => isFailedConclusion(job.conclusion)).slice(0, MAX_FAILED_JOBS)
  if (failedJobs.length === 0) {
    return fencedBlock(
      `No failed job metadata was available; the workflow concluded with ${run.conclusion}.`,
    )
  }

  const lines = []
  let annotationCount = 0
  for (const job of failedJobs) {
    lines.push(`failed job: ${truncate(job.name || 'unnamed job', 160)}`)
    const failedSteps = (job.steps || [])
      .filter((step) => isFailedConclusion(step.conclusion))
      .slice(0, 3)
    for (const step of failedSteps) {
      lines.push(`  failed step: ${truncate(step.name || 'unnamed step', 160)}`)
    }
    if (annotationCount >= MAX_ANNOTATIONS) continue
    try {
      const annotations = await api.listJobAnnotations(job.id)
      if (!Array.isArray(annotations)) continue
      for (const annotation of annotations) {
        if (annotationCount >= MAX_ANNOTATIONS) break
        if (annotation.annotation_level !== 'failure') continue
        const message = truncate(annotation.message, 320)
        if (!message) continue
        lines.push(`  annotation: ${message}`)
        annotationCount += 1
      }
    } catch {
      // Annotations need checks: read and can be unavailable for startup or
      // cancelled-adjacent failures. The failed job/step names still stand.
    }
  }

  let text = lines.join('\n')
  if (text.length > MAX_EXCERPT_CHARS) {
    text = `${text.slice(0, MAX_EXCERPT_CHARS - 1)}…`
  }
  return fencedBlock(text)
}

function renderFailureDetails(run, excerpt) {
  return [
    `- Workflow: \`${MONITORS[normalizePath(run.path)].name}\``,
    `- Trigger: \`${run.event}\``,
    `- Triggered: ${formatTime(run.run_started_at || run.created_at)}`,
    `- Run: [run #${run.run_number}, attempt ${runAttempt(run)}](${run.html_url})`,
    `- Conclusion: \`${run.conclusion}\``,
    '',
    '### Failure excerpt',
    '',
    excerpt,
  ].join('\n')
}

function renderFailureBody(run, key, createdToken, excerpt) {
  const config = MONITORS[key]
  const token = eventToken(run)
  return [
    `# CI failure: ${config.name}`,
    '',
    issueMarker(key),
    createdMarker(createdToken),
    '',
    '## Current failure',
    '',
    latestMarker(token),
    renderFailureDetails(run, excerpt),
    '',
    'An eligible successful run of this workflow will comment here and close the issue. Cancelled and skipped runs do not change the alert.',
    '',
  ].join('\n')
}

function renderFailureComment(run, excerpt) {
  const token = eventToken(run)
  return [
    failureCommentMarker(token),
    `**Failure — run #${run.run_number}, attempt ${runAttempt(run)}** at ${formatTime(run.run_started_at || run.created_at)}`,
    '',
    `[Open the run](${run.html_url})`,
    '',
    '### Failure excerpt',
    '',
    excerpt,
    '',
  ].join('\n')
}

function renderRecoveryComment(run) {
  const token = eventToken(run)
  return [
    recoveryCommentMarker(token),
    `**Recovered — run #${run.run_number}, attempt ${runAttempt(run)}** at ${formatTime(run.run_started_at || run.created_at)}`,
    '',
    `[Open the successful run](${run.html_url})`,
    '',
    'This workflow is green again, so the alert is being closed.',
    '',
  ].join('\n')
}

function hasMarker(text, marker) {
  return typeof text === 'string' && text.includes(marker)
}

function findOpenIssue(issues, key) {
  const marker = issueMarker(key)
  return issues
    .filter((issue) => !issue.pull_request && hasMarker(issue.body, marker))
    .sort((a, b) => a.number - b.number)[0]
}

async function alertFailure(api, run, key, log) {
  const excerpt = await buildFailureExcerpt(api, run)
  const issues = await api.listOpenAlertIssues(ALERT_LABEL)
  const issue = findOpenIssue(issues, key)
  const token = eventToken(run)

  if (!issue) {
    const body = renderFailureBody(run, key, token, excerpt)
    await api.createIssue({
      title: `CI failure: ${MONITORS[key].name}`,
      body,
      labels: [ALERT_LABEL],
    })
    log(`created alert issue for ${MONITORS[key].name} (run ${run.id})`)
    return { action: 'created' }
  }

  const comments = await api.listIssueComments(issue.number)
  const createdToken = (issue.body || '').match(CREATED_RE)?.[1] || token
  const createdByThisRun = createdToken === token
  let changed = false

  // Use separate body and comment markers. If either write succeeds and the
  // other fails, a notifier rerun repairs only the missing half.
  if (!createdByThisRun) {
    const marker = failureCommentMarker(token)
    if (!comments.some((comment) => hasMarker(comment.body, marker))) {
      await api.createComment(issue.number, renderFailureComment(run, excerpt))
      changed = true
    }
  }
  const latest = latestMarker(token)
  if (!hasMarker(issue.body, latest)) {
    const body = renderFailureBody(run, key, createdToken, excerpt)
    await api.updateIssue(issue.number, { body })
    changed = true
  }

  log(
    changed
      ? `updated alert issue #${issue.number} for ${MONITORS[key].name} (run ${run.id})`
      : `alert issue #${issue.number} already records run ${run.id}`,
  )
  return { action: changed ? 'updated' : 'unchanged', issue: issue.number }
}

async function recover(api, run, key, log) {
  const issues = await api.listOpenAlertIssues(ALERT_LABEL)
  const issue = findOpenIssue(issues, key)
  if (!issue) {
    log(`no open alert issue for ${MONITORS[key].name} (run ${run.id})`)
    return { action: 'none' }
  }

  const comments = await api.listIssueComments(issue.number)
  const marker = recoveryCommentMarker(eventToken(run))
  if (!comments.some((comment) => hasMarker(comment.body, marker))) {
    await api.createComment(issue.number, renderRecoveryComment(run))
  }
  await api.closeIssue(issue.number, 'completed')
  log(`closed alert issue #${issue.number} for ${MONITORS[key].name} (run ${run.id})`)
  return { action: 'recovered', issue: issue.number }
}

export async function notify({ api, runId, log = () => {} }) {
  const run = await api.getRun(runId)
  const key = normalizePath(run.path)
  const config = MONITORS[key]
  if (!config) return { action: 'skipped', reason: 'unmonitored-workflow' }
  if (run.status && run.status !== 'completed') {
    return { action: 'skipped', reason: 'not-completed' }
  }
  if (!config.events.includes(run.event)) {
    return { action: 'skipped', reason: 'ignored-event' }
  }
  if (run.head_branch && run.head_branch !== 'main') {
    return { action: 'skipped', reason: 'not-main' }
  }
  if (!(await isAuthoritativeRun(api, run, config))) {
    return { action: 'skipped', reason: 'older-run' }
  }

  if (isFailedConclusion(run.conclusion)) return alertFailure(api, run, key, log)
  if (run.conclusion === 'success') return recover(api, run, key, log)
  return { action: 'skipped', reason: 'neutral-conclusion' }
}

export class GitHubApi {
  constructor({ token, owner, repo, fetchImpl = fetch, baseUrl = 'https://api.github.com' }) {
    if (!token) throw new Error('GH_TOKEN or GITHUB_TOKEN is required')
    this.token = token
    this.owner = owner
    this.repo = repo
    this.fetchImpl = fetchImpl
    this.baseUrl = baseUrl
  }

  async request(method, path, body) {
    const response = await this.fetchImpl(`${this.baseUrl}${path}`, {
      method,
      headers: {
        Accept: 'application/vnd.github+json',
        Authorization: `Bearer ${this.token}`,
        'X-GitHub-Api-Version': '2022-11-28',
        ...(body ? { 'Content-Type': 'application/json' } : {}),
      },
      body: body ? JSON.stringify(body) : undefined,
    })
    if (!response.ok) {
      const detail = (await response.text()).slice(0, 400)
      throw new Error(`GitHub API ${method} ${path} failed (${response.status}): ${detail}`)
    }
    if (response.status === 204) return null
    const text = await response.text()
    return text ? JSON.parse(text) : null
  }

  getRun(runId) {
    return this.request('GET', `/repos/${this.owner}/${this.repo}/actions/runs/${runId}`)
  }

  listWorkflowRuns(workflowId, { event, branch = 'main' }) {
    const query = new URLSearchParams({
      event,
      branch,
      per_page: '50',
      exclude_pull_requests: 'true',
    })
    return this.request(
      'GET',
      `/repos/${this.owner}/${this.repo}/actions/workflows/${workflowId}/runs?${query}`,
    ).then((data) => data.workflow_runs || [])
  }

  listRunJobs(runId) {
    return this.request(
      'GET',
      `/repos/${this.owner}/${this.repo}/actions/runs/${runId}/jobs?filter=latest&per_page=100`,
    ).then((data) => data.jobs || [])
  }

  listJobAnnotations(jobId) {
    return this.request(
      'GET',
      `/repos/${this.owner}/${this.repo}/check-runs/${jobId}/annotations?per_page=50`,
    )
  }

  async paginate(path) {
    const results = []
    for (let page = 1; page <= 20; page++) {
      const separator = path.includes('?') ? '&' : '?'
      const batch = await this.request('GET', `${path}${separator}per_page=100&page=${page}`)
      if (!Array.isArray(batch) || batch.length === 0) break
      results.push(...batch)
      if (batch.length < 100) break
    }
    return results
  }

  listOpenAlertIssues(label) {
    return this.paginate(
      `/repos/${this.owner}/${this.repo}/issues?state=open&labels=${encodeURIComponent(label)}`,
    )
  }

  listIssueComments(issueNumber) {
    return this.paginate(`/repos/${this.owner}/${this.repo}/issues/${issueNumber}/comments`)
  }

  createIssue({ title, body, labels }) {
    return this.request('POST', `/repos/${this.owner}/${this.repo}/issues`, { title, body, labels })
  }

  updateIssue(issueNumber, { body }) {
    return this.request('PATCH', `/repos/${this.owner}/${this.repo}/issues/${issueNumber}`, { body })
  }

  createComment(issueNumber, body) {
    return this.request(
      'POST',
      `/repos/${this.owner}/${this.repo}/issues/${issueNumber}/comments`,
      { body },
    )
  }

  closeIssue(issueNumber, stateReason = 'completed') {
    return this.request('PATCH', `/repos/${this.owner}/${this.repo}/issues/${issueNumber}`, {
      state: 'closed',
      state_reason: stateReason,
    })
  }
}

async function main() {
  const eventPath = process.env.GITHUB_EVENT_PATH
  const repository = process.env.GITHUB_REPOSITORY || ''
  const [owner, repo] = repository.split('/')
  const token = process.env.GH_TOKEN || process.env.GITHUB_TOKEN
  if (!eventPath) throw new Error('GITHUB_EVENT_PATH is required')
  if (!owner || !repo) throw new Error(`GITHUB_REPOSITORY must be owner/repo, got "${repository}"`)

  const payload = JSON.parse(await readFile(eventPath, 'utf8'))
  const runId = payload.workflow_run?.id
  if (!Number.isInteger(runId)) {
    console.log('not a workflow_run completion event — nothing to do')
    return
  }

  const api = new GitHubApi({ token, owner, repo })
  const result = await notify({
    api,
    runId,
    log: (message) => console.log(`[ci-alert] ${message}`),
  })
  if (result.action === 'skipped') {
    console.log(`[ci-alert] skipped run ${runId}: ${result.reason}`)
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    console.error(`[ci-alert] failed: ${error.message}`)
    process.exitCode = 1
  })
}
