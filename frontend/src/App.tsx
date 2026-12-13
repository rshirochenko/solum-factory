import { useMemo, useState } from 'react'
import type { FormEvent } from 'react'

type PongResponse = {
  reply: string
  echo?: string | null
  requestId: number
  serverTime: string
  service: string
  version: string
  clientId?: string | null
}

type HistoryEntry = {
  id: string
  sentAt: number
  latencyMs: number
  message: string
  response: PongResponse
}

const CLIENT_ID = 'solum-ui'

async function sendPing(message: string): Promise<{ response: PongResponse; latencyMs: number }> {
  const started = performance.now()
  const result = await fetch('/api/ping', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      message: message || undefined,
      clientId: CLIENT_ID,
    }),
  })
  const latencyMs = Math.round(performance.now() - started)
  if (!result.ok) {
    throw new Error(`Ping failed with HTTP ${result.status}`)
  }
  const response = (await result.json()) as PongResponse
  return { response, latencyMs }
}

export default function App() {
  const [message, setMessage] = useState('hello from solum')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [latest, setLatest] = useState<HistoryEntry | null>(null)
  const [history, setHistory] = useState<HistoryEntry[]>([])
  const [pulseKey, setPulseKey] = useState(0)

  const averageLatency = useMemo(() => {
    if (history.length === 0) return null
    const total = history.reduce((sum, entry) => sum + entry.latencyMs, 0)
    return Math.round(total / history.length)
  }, [history])

  async function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    setBusy(true)
    setError(null)
    try {
      const { response, latencyMs } = await sendPing(message.trim())
      const entry: HistoryEntry = {
        id: `${response.requestId}-${Date.now()}`,
        sentAt: Date.now(),
        latencyMs,
        message: message.trim() || '(empty)',
        response,
      }
      setLatest(entry)
      setHistory((prev) => [entry, ...prev].slice(0, 8))
      setPulseKey((value) => value + 1)
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Unknown ping failure')
    } finally {
      setBusy(false)
    }
  }

  return (
    <main className="mx-auto flex min-h-screen w-full max-w-5xl flex-col gap-10 px-6 py-10 md:px-10 md:py-16">
      <header className="animate-rise space-y-4">
        <p className="text-sm font-semibold tracking-[0.22em] text-[color:var(--moss)] uppercase">
          Solum Factory
        </p>
        <h1 className="max-w-3xl font-serif text-4xl leading-tight text-[color:var(--ink)] md:text-6xl">
          Ping the Rust line. Watch the factory answer.
        </h1>
        <p className="max-w-2xl text-base text-[color:var(--ink)]/75 md:text-lg">
          A small React + Tailwind console talking to an Axum backend. Send a ping, measure
          round-trip latency, and keep a short history of every pong.
        </p>
      </header>

      <section className="animate-rise grid gap-8 md:grid-cols-[1.1fr_0.9fr]" style={{ animationDelay: '80ms' }}>
        <form
          onSubmit={onSubmit}
          className="space-y-5 rounded-[28px] border border-[color:var(--line)] bg-white/70 p-6 shadow-[0_24px_60px_rgba(20,32,27,0.08)] backdrop-blur"
        >
          <label className="block space-y-2">
            <span className="text-sm font-medium tracking-wide text-[color:var(--ink)]/70">
              Message
            </span>
            <input
              value={message}
              onChange={(event) => setMessage(event.target.value)}
              maxLength={280}
              placeholder="Optional payload to echo"
              className="w-full rounded-2xl border border-[color:var(--line)] bg-[color:var(--fog)] px-4 py-3 outline-none transition focus:border-[color:var(--moss)] focus:ring-4 focus:ring-[color:var(--leaf)]/20"
            />
          </label>

          <div className="flex flex-wrap items-center gap-3">
            <button
              type="submit"
              disabled={busy}
              className="rounded-2xl bg-[color:var(--moss)] px-5 py-3 font-semibold text-white transition hover:bg-[color:var(--leaf)] disabled:cursor-not-allowed disabled:opacity-60"
            >
              {busy ? 'Pinging…' : 'Send ping'}
            </button>
            {averageLatency !== null ? (
              <p className="text-sm text-[color:var(--ink)]/65">
                Avg latency <span className="font-semibold text-[color:var(--ink)]">{averageLatency} ms</span>
              </p>
            ) : null}
          </div>

          {error ? (
            <p className="rounded-2xl border border-red-200 bg-red-50 px-4 py-3 text-sm text-red-700">
              {error}
            </p>
          ) : null}
        </form>

        <aside
          key={pulseKey}
          className={`rounded-[28px] border border-[color:var(--line)] bg-[color:var(--ink)] p-6 text-white shadow-[0_24px_60px_rgba(20,32,27,0.18)] ${
            latest ? 'animate-pulse-ring' : ''
          }`}
        >
          <p className="text-sm tracking-[0.18em] text-white/55 uppercase">Latest pong</p>
          {latest ? (
            <div className="mt-4 space-y-3">
              <p className="font-serif text-4xl">{latest.response.reply}</p>
              <p className="text-sm text-white/70">
                request #{latest.response.requestId} · {latest.latencyMs} ms ·{' '}
                {new Date(latest.response.serverTime).toLocaleTimeString()}
              </p>
              <dl className="grid gap-2 text-sm text-white/80">
                <div className="flex justify-between gap-4 border-t border-white/10 pt-2">
                  <dt>Echo</dt>
                  <dd className="text-right">{latest.response.echo ?? '—'}</dd>
                </div>
                <div className="flex justify-between gap-4 border-t border-white/10 pt-2">
                  <dt>Service</dt>
                  <dd className="text-right">
                    {latest.response.service}@{latest.response.version}
                  </dd>
                </div>
                <div className="flex justify-between gap-4 border-t border-white/10 pt-2">
                  <dt>Client</dt>
                  <dd className="text-right">{latest.response.clientId ?? '—'}</dd>
                </div>
              </dl>
            </div>
          ) : (
            <p className="mt-6 text-white/65">No pongs yet. Send the first ping to warm the line.</p>
          )}
        </aside>
      </section>

      <section className="animate-rise space-y-4" style={{ animationDelay: '160ms' }}>
        <div className="flex items-end justify-between gap-4">
          <h2 className="font-serif text-2xl md:text-3xl">Recent history</h2>
          <p className="text-sm text-[color:var(--ink)]/55">{history.length} kept locally</p>
        </div>
        {history.length === 0 ? (
          <p className="rounded-[24px] border border-dashed border-[color:var(--line)] px-5 py-8 text-[color:var(--ink)]/55">
            History appears here after the first successful round trip.
          </p>
        ) : (
          <ul className="space-y-3">
            {history.map((entry) => (
              <li
                key={entry.id}
                className="grid gap-2 rounded-[22px] border border-[color:var(--line)] bg-white/65 px-5 py-4 md:grid-cols-[1fr_auto_auto]"
              >
                <div>
                  <p className="font-medium">{entry.message}</p>
                  <p className="text-sm text-[color:var(--ink)]/55">
                    #{entry.response.requestId} · {new Date(entry.sentAt).toLocaleTimeString()}
                  </p>
                </div>
                <p className="text-sm font-semibold text-[color:var(--moss)]">{entry.response.reply}</p>
                <p className="text-sm text-[color:var(--ink)]/70">{entry.latencyMs} ms</p>
              </li>
            ))}
          </ul>
        )}
      </section>
    </main>
  )
}
