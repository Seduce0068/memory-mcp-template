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
- `workers/mcp-gateway/`: OAuth / SEP-1046 M2M gateway, `worker.auth.test.js`, and
  `worker.env-parse.test.js`. **Canonical source of truth is
  `Seduce0068/passkey-gateway-template` (`workers/mcp-gateway/`)**; this copy is kept in sync
  one-way so standalone deployment (`scripts/deploy-memory-gw.rs`) and tests remain self-contained.
  Do not diverge here—land changes in `passkey-gateway-template` first, then sync.
- `scripts/`: Rust deployment helpers (`deploy_common.rs` shared module; `deploy-memory-mcp.rs`,
  `deploy-memory-gw.rs`; run with `rust-script`). Legacy `.sh` deploy scripts are retired.
- `.github/workflows/`: Worker regression tests (`tests.yml`) and Betterleaks commit scan (`secret-scan.yml`).
- `README.md`: Architecture, endpoints, MCP tools, auth contract, and deployment prerequisites.

## Verification

Run the checks enforced by `.github/workflows/tests.yml`:

```bash
# Rust deploy script compile check
tmp_dir="$(mktemp -d)"
trap 'rm -rf "$tmp_dir"' EXIT
for f in scripts/*.rs; do
  crate=bin
  if [ "$(basename "$f")" = "deploy_common.rs" ]; then
    crate=lib
  fi
  rustc --edition 2021 --crate-type "$crate" --emit=metadata -o "$tmp_dir/$(basename "$f" .rs).rmeta" "$f"
done

# Worker auth and contract regression tests
node --test workers/memory-mcp/worker.auth.test.js workers/mcp-gateway/worker.auth.test.js workers/mcp-gateway/worker.env-parse.test.js
```
