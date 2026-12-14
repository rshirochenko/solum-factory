# Cloudflare Access for `/ui` and admin (Zero Trust free)

Human-facing Worker routes (`/ui`, `/`, `/admin*`) require a valid
`Cf-Access-Jwt-Assertion` JWT. Machine callers keep using `ROUTER_API_KEY` on
`/v1/*` (plus Workers Rate Limiting). Access JWT is **not** folded into `/v1/*`
auth — use `ROUTER_API_KEY` for API clients; optionally put Access service
tokens in front of selected paths at the Zero Trust application layer.

**Fail closed:** if `CF_ACCESS_TEAM_DOMAIN` or `CF_ACCESS_AUD` are unset, or the
JWT is missing/invalid/expired/wrong AUD, those routes return **403**.

Never commit team domains or AUD tags — this repo is public. Set them only as
Worker **vars** or **secrets** in the Cloudflare dashboard / Wrangler CLI.

Related: [`DEPLOYMENT.md`](DEPLOYMENT.md), [`CLOUDFLARE_PRODUCTION.md`](CLOUDFLARE_PRODUCTION.md).

## Owner checklist (Zero Trust free — one-time)

1. **Create a Zero Trust / Cloudflare One team** (Free plan is enough):
   - [Cloudflare Zero Trust](https://one.dash.cloudflare.com/) → create a team
     if you do not already have one.
   - Note the **team name** (used as `https://<team>.cloudflareaccess.com`).

2. **Add an Access application** for the Worker host (or path):
   - Zero Trust → **Access controls** → **Applications** → **Add an application**
     → **Self-hosted**.
   - Application domain: your `*.workers.dev` host
     (e.g. `solum-router.<account>.workers.dev`) — protect `/ui` and `/admin*`
     (or the whole host if you prefer Access at the edge for browsers).
   - Identity: allow **your email** (One-time PIN / Google / GitHub — any IdP
     available on the Free plan).
   - Save, then open **Additional settings** and copy the
     **Application Audience (AUD) Tag**.

3. **Set Worker vars** (do **not** put values in `wrangler.jsonc` in git):

   ```bash
   # From repo root — values never committed
   npx wrangler@4 secret put CF_ACCESS_TEAM_DOMAIN -c backend/wrangler.jsonc
   # paste: https://<your-team>.cloudflareaccess.com   (or bare team name)

   npx wrangler@4 secret put CF_ACCESS_AUD -c backend/wrangler.jsonc
   # paste: Application Audience (AUD) Tag from step 2
   ```

   Dashboard alternative: Workers & Pages → `solum-router` → Settings →
   Variables and Secrets → add `CF_ACCESS_TEAM_DOMAIN` and `CF_ACCESS_AUD`.

4. **Confirm fail-closed before Access is configured:**
   `curl -i https://<worker>/ui` → **403**.

5. **Confirm Access login:** open `/ui` in a browser → Cloudflare Access login
   → your email → status page loads.

6. **Optional — Access service tokens** (edge / selected paths):
   - Zero Trust → Access → **Service auth** → create a service token.
   - Prefer `ROUTER_API_KEY` for `/v1/*` machine callers. Service tokens can
     protect additional Access applications if you extend the Access policy
     beyond `/ui`/`/admin*`.

## What the Worker verifies

| Check | Behavior |
|---|---|
| Config present | `CF_ACCESS_TEAM_DOMAIN` + `CF_ACCESS_AUD` required for `/ui` & `/admin*` |
| Header | `Cf-Access-Jwt-Assertion` (not the cookie alone) |
| JWKS | Fetched from `{issuer}/cdn-cgi/access/certs`, cached ~1h per isolate |
| JWT | RS256, `iss`, `aud`, `exp` (+ `nbf`/`iat` leeway 60s) |
| `/healthz`, `/validate` | Not gated by Access (smoke / probes) |
| `/v1/*` | `ROUTER_API_KEY` + rate limits (Access not applied here) |

## Local / unit tests

```bash
cargo test -p router-worker access::
```

Fixtures sign RS256 JWTs in-process (valid / expired / wrong AUD / missing).
