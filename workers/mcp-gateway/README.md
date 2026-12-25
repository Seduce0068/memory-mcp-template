# workers/mcp-gateway

このディレクトリは、[`Seduce0068/passkey-gateway-template`](https://github.com/Seduce0068/passkey-gateway-template)
の `workers/mcp-gateway/` を正本（Single Source of Truth）とする同期コピーです。

## 同期ポリシー

- 機能変更・バグ修正は `Seduce0068/passkey-gateway-template` 側の `workers/mcp-gateway/` で実施し、
  本リポジトリには一方向同期で反映します。
- 本リポジトリに同梱している理由は、`scripts/deploy-memory-gw.rs` による単体デプロイと
  `npm test` による回帰検証を自己完結させるためです。
- 同期対象ファイル:
  - `worker.js`
  - `worker.auth.test.js`
  - `worker.env-parse.test.js`
- 同期後はリポジトリルートで `npm test` を実行し、全テストの合格を確認してください。
