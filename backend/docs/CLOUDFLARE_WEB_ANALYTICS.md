# Cloudflare Web Analytics on `/ui`

Cookieless page analytics for the Solum `/ui` console. No Node bundler; the
beacon is a plain script tag injected when a token is configured.

## Owner checklist (Cloudflare dashboard)

1. Cloudflare dashboard → **Analytics & Logs** → **Web Analytics** → **Add a
   site** (or open an existing Web Analytics site).
2. Point the site at your Workers hostname (e.g. `solum-router.<account>.workers.dev`)
   or custom domain that serves `/ui`.
3. Copy the **JavaScript snippet token** (the `token` value inside
   `data-cf-beacon`). Do **not** commit it to this public repo.
4. Configure the token for the process that serves `/ui`:

   **Self-hosted `router-bin` (env):**

   ```bash
   export CF_WEB_ANALYTICS_TOKEN='…'   # or ROUTER_CF_WEB_ANALYTICS_TOKEN
   ```

   **Cloudflare Worker (preferred: encrypted secret):**

   ```bash
   npx wrangler@4 secret put CF_WEB_ANALYTICS_TOKEN -c backend/wrangler.jsonc
   ```

   A Wrangler `var` also works (the token appears in HTML anyway), but secrets
   keep it out of the committed `wrangler.jsonc`.

5. Reload `/ui` (and `/ui/login`). View source: you should see
   `static.cloudflareinsights.com/beacon.min.js` only when the token is set.
6. Confirm hits in the Cloudflare Web Analytics dashboard after a few page loads.

## Behaviour

| Token | `/ui` HTML |
|---|---|
| unset / empty | No beacon script |
| set | Cookieless Cloudflare Insights beacon |

There is no Content-Security-Policy on `/ui` today. If you add one later, allow
`https://static.cloudflareinsights.com` for script-src (and the Insights beacon
endpoints Cloudflare documents for connect-src).

## Related

- Usage dashboard JSON: `GET /admin/v1/metrics/usage` (Postgres views over
  `router.model_router_request_telemetry`)
- Access gate for `/ui`: [`CLOUDFLARE_ACCESS.md`](CLOUDFLARE_ACCESS.md) (when enabled)
