# AGENTS.md

## Scope and Sanitization Boundary

- This repository is a **public, sanitized template** for a cross-harness shared-memory MCP server
  (`workers/memory-mcp/`) and OAuth / M2M gateway (`workers/mcp-gateway/`) on Cloudflare Workers.
- **Never** commit real domains, personal identifiers, local absolute paths, or live secrets.
  Use placeholders (`<owner>`, `your.example.com`, `client.example.com`) in templates and docs.
- Keep auth and deployment fail-closed: `MEMORY_TOKEN` must never default to empty,
  `ALLOWED_REDIRECT_ORIGINS` is required for gateway deployment, and generated local env files must
  use mode `0600`.
- Remember the trust boundary: `memory-mcp` exposes a single shared Durable Object graph to all
  authorized token holders without per-tenant isolation.

## Repository Layout

- `workers/memory-mcp/`: Shared memory MCP server (Durable Objects) and `worker.auth.test.js`.
- `workers/mcp-gateway/`: OAuth / SEP-1046 M2M gateway, `worker.auth.test.js`, and `worker.env-parse.test.js`.
- `scripts/`: Deployment helpers (`deploy-memory-mcp.{rs,sh}`, `deploy-memory-gw.{rs,sh}`).
- `.github/workflows/`: Worker regression tests (`tests.yml`) and Betterleaks commit scan (`secret-scan.yml`).
- `README.md`: Architecture, endpoints, MCP tools, auth contract, and deployment prerequisites.

## Verification

Run the checks enforced by `.github/workflows/tests.yml`:

```bash
# Shell syntax check
for f in scripts/*.sh; do bash -n "$f"; done

# Worker auth and contract regression tests
node --test workers/memory-mcp/worker.auth.test.js workers/mcp-gateway/worker.auth.test.js workers/mcp-gateway/worker.env-parse.test.js
```
