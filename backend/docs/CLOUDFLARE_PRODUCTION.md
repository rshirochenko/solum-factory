# Cloudflare production deploy (scoped token + GitHub Environment)

Hardens Worker deploys so CI never uses a global Cloudflare API key, and so
deploys only run from `main` after verification gates.

Related workflow: [`.github/workflows/deploy-cloudflare.yml`](../../.github/workflows/deploy-cloudflare.yml).
Foreman scheduler deploy workflow: [`.github/workflows/deploy-foreman.yml`](../../.github/workflows/deploy-foreman.yml) (see [`factory/docs/FOREMAN_CF.md`](../../factory/docs/FOREMAN_CF.md); also needs **Workflows → Edit** on the scoped token when deploying `solum-foreman`).
General Workers Free guide: [`DEPLOYMENT.md`](DEPLOYMENT.md).
Protect `/ui` + admin with Access: [`CLOUDFLARE_ACCESS.md`](CLOUDFLARE_ACCESS.md).

## Owner checklist (manual — one-time)

Do these in the Cloudflare and GitHub dashboards. The workflow **skips cleanly**
(exit 0 + notice) until the production environment secrets exist.

1. **Create a scoped Cloudflare API token** (never the Global API Key):
   - Cloudflare dashboard → **My Profile** → **API Tokens** → **Create Token**.
   - Use a custom token with:
     - Permission: **Account → Workers Scripts → Edit**
     - Account resources: **Include →** account `62646d38…` only
   - Set an **expiry** (recommended ≤ 90 days). Rotate before it lapses.
   - Copy the token once; it is shown only at creation time.

2. **Create GitHub Environment `production`:**
   - Repo → **Settings** → **Environments** → **New environment** → name `production`.
   - **Deployment branches**: restrict to **Selected branches** → `main` only.
   - Do **not** add required reviewers unless you intentionally want manual
     approval on every deploy (the workflow will wait on that gate).

3. **Add environment secrets** on `production` (Environment secrets, not repo secrets):
   - `CLOUDFLARE_API_TOKEN` — the scoped token from step 1
   - `CLOUDFLARE_ACCOUNT_ID` — Cloudflare account id for `62646d38…`

4. **Worker runtime secrets** (encrypted Cloudflare secrets — never `vars` in
   `backend/wrangler.jsonc`):

   ```bash
   npx wrangler@4 secret put ROUTER_API_KEY -c backend/wrangler.jsonc
   npx wrangler@4 secret put OPENAI_API_KEY -c backend/wrangler.jsonc
   npx wrangler@4 secret put ANTHROPIC_API_KEY -c backend/wrangler.jsonc
   npx wrangler@4 secret put ADMIN_PASSWORD -c backend/wrangler.jsonc
   ```

5. **Optional:** remove any legacy **repository**-level `CLOUDFLARE_API_TOKEN`
   once the environment secret works, so deploys cannot bypass the `production`
   environment.

## What the workflow enforces

| Control | Behavior |
|---|---|
| Triggers | `push` to `main` (path-filtered) + `workflow_dispatch` only |
| Branch | Jobs no-op unless `github.ref == refs/heads/main` |
| Gates (`needs:`) | Waits for Rust tests, TLA+/Lean/Kani, Proof report, cargo-deny, cargo-audit |
| Environment | Deploy job uses `environment: production` |
| Permissions | Deploy job `contents: read` only |
| Missing secrets | Notice + skip (not a failure) |
| Wrangler `vars` | `validate_factory.py` fails if secret-looking keys appear under `vars` |
| Preview URLs | `preview_urls: false` in both wrangler configs (keep `workers_dev` until custom domain) |
| Rate limits | `ratelimits` bindings + non-secret `RATE_LIMIT_*` vars (never put API keys in `vars`) |

## Local / manual deploy (operator laptop)

Still allowed with a local scoped token (never commit it):

```bash
export CLOUDFLARE_API_TOKEN=…   # scoped Workers Scripts:Edit; never commit
export CLOUDFLARE_ACCOUNT_ID=…  # never commit
rustup target add wasm32-unknown-unknown
cargo install worker-build
npx wrangler@4 deploy -c backend/wrangler.jsonc
```

## Rotation

When the token nears expiry: create a new scoped token → update the
`production` environment secret → delete the old token in Cloudflare.
