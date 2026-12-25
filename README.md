# memory-mcp-template

## 概要

クロスハーネス（複数の AI エージェント環境）で共有するメモリ用
MCP サーバーと OAuth ゲートウェイのテンプレートです。
Cloudflare Workers と Durable Objects を前提とし、運用リポジトリから
機微情報を除いて公開できる形にサニタイズされています。

## 構成

- `workers/memory-mcp/` — 共有メモリ用 MCP サーバー（Durable Objects）
- `workers/mcp-gateway/` — OAuth ゲートウェイ（正本は
  [`Seduce0068/passkey-gateway-template`](https://github.com/Seduce0068/passkey-gateway-template)
  の `workers/mcp-gateway/`。単体テンプレート実行・テスト用の同期コピー）
- `scripts/deploy-memory-mcp.rs`（`rust-script`）— メモリ MCP のデプロイ手順
- `scripts/deploy-memory-gw.rs`（`rust-script`）— ゲートウェイのデプロイ手順

## 同期ポリシー（`workers/mcp-gateway`）

- `workers/mcp-gateway/` の正本（Single Source of Truth）は
  [`Seduce0068/passkey-gateway-template`](https://github.com/Seduce0068/passkey-gateway-template)
  側の `workers/mcp-gateway/` です。
- 本リポジトリは `scripts/deploy-memory-gw.rs` による単体デプロイと回帰テストを
  自己完結させるため、正本からの一方向同期コピーを同梱しています。
- `workers/mcp-gateway/` の機能追加・バグ修正は正本リポジトリ側で行い、
  本リポジトリには一方向同期で取り込んでください（本リポジトリ側での直接改変によるドリフトを避けます）。
- 同期後は `npm test` で `workers/mcp-gateway/` を含む全テストが通ることを確認してください。

## サニタイズ方針

- 実ドメイン、個人を特定する情報、ローカルの絶対パス、秘密情報は
  含みません。置換が必要な箇所はプレースホルダ（`<owner>`、
  `your.example.com` 等）で表記しています。
- 導入時はプレースホルダを自身の値へ置換してください。秘密情報は
  コードに埋め込まず、環境変数や secret 管理に置いてください。
- `.env` 等の秘密ファイルはコミットしないでください。

## MCP 契約・認証・必須設定

### エンドポイント

- memory-mcp: `POST /mcp`（JSON-RPC）
- gateway: `GET /.well-known/oauth-authorization-server`、`GET /.well-known/oauth-protected-resource`、`POST /register`、`GET/POST /authorize`、`POST /token`、`POST /mcp`、`GET /cli/tools`、`POST /cli/call`

### 提供ツール（memory-mcp）

`create_entities` / `create_relations` / `add_observations` / `delete_entities` / `delete_observations` / `delete_relations` / `read_graph` / `search_nodes` / `open_nodes`

### 認証

- memory-mcp: `MEMORY_TOKEN`（Bearer）。未設定または不一致は 401。
- gateway: `APPROVAL_CODE`（承認）、`CLI_TOKEN`（/cli）、M2M JWT（設定時）。`ALLOWED_REDIRECT_ORIGINS` は必須です（未設定時はリダイレクトを許可しません）。デプロイスクリプトは未設定時に停止します。
- gateway の refresh_token は更新のたびにローテーションし、`jti` 単位で `RATE_LIMITER` による単回使用を強制します。使用済みトークンの再利用は 400 `invalid_grant` になります。
  - 単回使用の記録はトークン内ではなく `RATE_LIMITER`（Durable Object）に依存するため、バインディングが無い・応答不能の場合は fail-closed で更新を拒否します（デプロイスクリプトは `RATE_LIMITER` を常にバインドします）。
  - `jti` を持たない旧 refresh_token は互換のため受理し、再利用検知の対象外です（トークン自身の有効期限まで有効）。新規発行分はすべて `jti` 付きです。
  - 盗まれた refresh_token を先に使われた場合、正規クライアントは `invalid_grant` で検知できますが、攻撃側が得た新しいトークンを失効させる仕組みはありません（トークン一族の一括失効はステートレス設計では不可）。

```bash
export ALLOWED_REDIRECT_ORIGINS='https://client.example.com'
```

### 信頼境界

memory-mcp は単一共有グラフ（Durable Object `graph`）を全トークン保持者に公開します。データ分離・スコープ・監査境界はありません。トークン保持者は読み書き削除を含め全権限を持ちます。

### デプロイ前提と秘密情報

- 必要コマンド: `curl` / `jq` / `openssl` / `rust-script`
- Cloudflare 認証情報ファイル（`~/.config/cloudflare/` 配下）と対象ゾーン/ドメインの事前作成
- スクリプトが生成する秘密値（MEMORY_TOKEN / APPROVAL_CODE / TOKEN_SECRET）はローカル env ファイルへ 0600 で保存されます。共有・バックアップ時は除外し、ローテーション手順を運用に含めてください。

## ライセンス

AGPL-3.0（GNU Affero General Public License v3.0）。
詳細は `LICENSE` を参照してください。
