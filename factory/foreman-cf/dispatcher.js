// Private Cloudflare service Worker for foreman-cf.
// Maps pinned (automation, schedule) pairs to hard-coded GitHub Actions
// workflow_dispatch calls on rshirochenko/solum-factory (ref: main).
// Never interprets prompt text or messages as instructions.

const REPO = 'rshirochenko/solum-factory';
const REF = 'main';
const GH = 'https://api.github.com/repos/' + REPO;
const USER_AGENT = 'solum-foreman-dispatcher';
const RUNS_LIMIT = 10;
const MINUTE = 60_000;
const DEDUPE_BEFORE_MS = 5 * MINUTE;
const DEDUPE_AFTER_MS = 15 * MINUTE;
const DEDUPE_ACTIVE_MS = 15 * MINUTE;
const IDEMPOTENCY_RE = /^[a-f0-9]{24}-\d+:\d+$/;
const ACTIVE_STATUSES = new Set(['queued', 'in_progress', 'waiting', 'pending', 'requested']);

export const WORKFLOW_ALLOWLIST = Object.freeze({
  'upstream-sync/daily': Object.freeze({
    workflow: 'upstream-sync.yml',
    inputs: Object.freeze({}),
  }),
  'canary/daily': Object.freeze({
    workflow: 'canary.yml',
    inputs: Object.freeze({mode: 'daily'}),
  }),
  'canary/weekly-e2e': Object.freeze({
    workflow: 'canary.yml',
    inputs: Object.freeze({mode: 'e2e'}),
  }),
  'live-worker-smoke/daily': Object.freeze({
    workflow: 'live-worker-smoke.yml',
    inputs: Object.freeze({}),
  }),
  'mutants/weekly': Object.freeze({
    workflow: 'mutants.yml',
    inputs: Object.freeze({mode: 'full'}),
  }),
  'fuzz/nightly': Object.freeze({
    workflow: 'fuzz.yml',
    inputs: Object.freeze({mode: 'nightly'}),
  }),
  'security/daily': Object.freeze({
    workflow: 'security.yml',
    inputs: Object.freeze({open_issues: 'true'}),
  }),
  'refactor-signals/weekly': Object.freeze({
    workflow: 'refactor-signals.yml',
    inputs: Object.freeze({}),
  }),
  'agent-evals/weekly': Object.freeze({
    workflow: 'agent-evals.yml',
    inputs: Object.freeze({}),
  }),
  'deps-refresh/weekly': Object.freeze({
    workflow: 'deps-refresh.yml',
    inputs: Object.freeze({}),
  }),
});

const output = (value) => Response.json({output: JSON.stringify(value)});
const goodNumber = (n) => Number.isSafeInteger(n) && n > 0;
const iso = (n) => new Date(n).toISOString();
const parseDate = (t) => typeof t === 'string' ? Date.parse(t) : NaN;

class DispatchError extends Error {
  constructor(reason, retryable) {
    super(reason);
    this.reason = reason;
    this.retryable = retryable;
  }
}

async function boundedJson(response, byteLimit) {
  if (!response.body) throw new DispatchError('invalid_shape', false);
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let size = 0;
  let text = '';
  try {
    while (true) {
      const {done, value} = await reader.read();
      if (done) break;
      size += value.byteLength;
      if (size > byteLimit) {
        await reader.cancel();
        throw new DispatchError('size_limit', false);
      }
      text += decoder.decode(value, {stream: true});
    }
    return JSON.parse(text + decoder.decode());
  } catch (error) {
    if (error instanceof DispatchError) throw error;
    throw new DispatchError('invalid_json', false);
  } finally {
    reader.releaseLock();
  }
}

async function checkedFetch(net, url, init) {
  let response;
  try {
    response = await net(url, {
      ...init,
      redirect: 'manual',
      signal: AbortSignal.timeout(10_000),
    });
  } catch {
    throw new DispatchError('network_or_timeout', true);
  }
  if (response.status >= 300 && response.status < 400) {
    throw new DispatchError('redirect_blocked', false);
  }
  if (!response.ok) {
    if (response.status === 429 || response.headers.get('x-ratelimit-remaining') === '0') {
      throw new DispatchError('rate_limit', true);
    }
    if (response.status >= 500) {
      throw new DispatchError('http_' + response.status, true);
    }
    if (response.status === 401 || response.status === 403) {
      throw new DispatchError('access_denied', false);
    }
    throw new DispatchError('http_' + response.status, false);
  }
  return response;
}

function githubHeaders(token, contentType) {
  const headers = {
    Accept: 'application/vnd.github+json',
    'X-GitHub-Api-Version': '2022-11-28',
    'User-Agent': USER_AGENT,
    Authorization: 'Bearer ' + token,
  };
  if (contentType) headers['Content-Type'] = contentType;
  return headers;
}

async function findRecentRun(net, token, workflow, at) {
  const query = new URLSearchParams({
    branch: REF,
    per_page: String(RUNS_LIMIT),
  }).toString();
  const url = `${GH}/actions/workflows/${workflow}/runs?${query}`;
  const response = await checkedFetch(net, url, {
    method: 'GET',
    headers: githubHeaders(token),
  });
  const data = await boundedJson(response, 524_288);
  if (!Array.isArray(data?.workflow_runs)) {
    throw new DispatchError('invalid_shape', false);
  }
  for (const run of data.workflow_runs.slice(0, RUNS_LIMIT)) {
    if (!run || !goodNumber(run.id) || run.head_branch !== REF) continue;
    if (run.event !== 'workflow_dispatch' && run.event !== 'schedule') continue;
    const createdAt = parseDate(run.created_at);
    if (!Number.isFinite(createdAt)) continue;
    const inSlotWindow = createdAt >= at - DEDUPE_BEFORE_MS && createdAt <= at + DEDUPE_AFTER_MS;
    const activeNearby = ACTIVE_STATUSES.has(run.status)
      && createdAt >= at - DEDUPE_ACTIVE_MS
      && createdAt <= at + DEDUPE_AFTER_MS;
    if (inSlotWindow || activeNearby) {
      return {
        id: run.id,
        event: run.event,
        status: typeof run.status === 'string' ? run.status : 'unknown',
      };
    }
  }
  return null;
}

async function dispatchWorkflow(net, token, entry) {
  const url = `${GH}/actions/workflows/${entry.workflow}/dispatches`;
  const body = Object.keys(entry.inputs).length > 0
    ? {ref: REF, inputs: entry.inputs}
    : {ref: REF};
  await checkedFetch(net, url, {
    method: 'POST',
    headers: githubHeaders(token, 'application/json'),
    body: JSON.stringify(body),
  });
}

function logEvent(level, event, fields) {
  const line = JSON.stringify({event, repository: REPO, ...fields});
  if (level === 'error') console.error(line);
  else console.info(line);
}

export function dispatcherWorker(net = fetch) {
  return {
    async fetch(request, env = {}) {
      if (request.method !== 'POST' || request.url !== 'https://runner.internal/run') {
        return new Response(null, {status: 404});
      }
      let payload;
      try {
        payload = await boundedJson(request, 24_576);
      } catch {
        return new Response(null, {status: 400});
      }
      const {
        factory,
        automation,
        schedule,
        worker,
        stage,
        model,
        scheduledAt,
        idempotencyKey,
      } = payload ?? {};
      const at = parseDate(scheduledAt);
      const headerKey = request.headers.get('idempotency-key');
      const allowKey = typeof automation === 'string' && typeof schedule === 'string'
        ? `${automation}/${schedule}`
        : '';

      if (
        factory !== 'solum-factory'
        || worker !== 'dispatcher'
        || stage !== 'task'
        || model !== 'github-workflow-dispatch'
        || !Object.hasOwn(WORKFLOW_ALLOWLIST, allowKey)
        || !Number.isFinite(at)
        || at < 0
        || iso(at) !== scheduledAt
        || typeof idempotencyKey !== 'string'
        || !IDEMPOTENCY_RE.test(idempotencyKey)
        || (headerKey !== null && headerKey !== idempotencyKey)
      ) {
        return new Response(null, {status: 403});
      }

      const entry = WORKFLOW_ALLOWLIST[allowKey];
      const base = {
        repository: REPO,
        automation,
        schedule,
        workflow: entry.workflow,
        ref: REF,
        inputs: entry.inputs,
        scheduledAt,
        idempotencyKey,
      };

      const mode = String(env.DISPATCH_MODE ?? 'live').toLowerCase();
      if (mode !== 'live' && mode !== 'dry-run') {
        logEvent('error', 'foreman_dispatch_invalid_mode', {automation, schedule, mode});
        return output({...base, state: 'unavailable', reason: 'invalid_dispatch_mode'});
      }
      if (mode === 'dry-run') {
        logEvent('info', 'foreman_dispatch_dry_run', {automation, schedule, workflow: entry.workflow});
        return output({...base, state: 'dry_run'});
      }

      const token = env.GITHUB_DISPATCH_TOKEN;
      if (typeof token !== 'string' || !token.trim()) {
        logEvent('info', 'foreman_dispatch_not_configured', {automation, schedule, workflow: entry.workflow});
        return output({...base, state: 'not_configured'});
      }

      try {
        const existing = await findRecentRun(net, token, entry.workflow, at);
        if (existing) {
          logEvent('info', 'foreman_dispatch_deduped', {
            automation,
            schedule,
            workflow: entry.workflow,
            existingRunId: existing.id,
            existingEvent: existing.event,
          });
          return output({
            ...base,
            state: 'already_dispatched',
            existingRunId: existing.id,
            existingEvent: existing.event,
            existingStatus: existing.status,
          });
        }
        await dispatchWorkflow(net, token, entry);
        logEvent('info', 'foreman_dispatch_ok', {
          automation,
          schedule,
          workflow: entry.workflow,
          idempotencyKey,
        });
        return output({...base, state: 'dispatched'});
      } catch (error) {
        const reason = error instanceof DispatchError ? error.reason : 'unexpected_failure';
        const retryable = error instanceof DispatchError ? error.retryable : false;
        logEvent('error', 'foreman_dispatch_failed', {
          automation,
          schedule,
          workflow: entry.workflow,
          reason,
          retryable,
        });
        if (retryable) {
          return Response.json({error: reason}, {status: 503});
        }
        return output({...base, state: 'unavailable', reason});
      }
    },
  };
}

export default dispatcherWorker();
