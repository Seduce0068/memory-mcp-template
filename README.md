# memory-mcp-template

## 概要

クロスハーネス（複数の AI エージェント環境）で共有するメモリ用
MCP サーバーと OAuth ゲートウェイのテンプレートです。
Cloudflare Workers と Durable Objects を前提とし、運用リポジトリから
機微情報を除いて公開できる形にサニタイズされています。

## 構成

- `workers/memory-mcp/` — 共有メモリ用 MCP サーバー（Durable Objects）
- `workers/mcp-gateway/` — OAuth ゲートウェイ
- `scripts/deploy-memory-mcp.rs` / `scripts/deploy-memory-mcp.sh`
  — メモリ MCP のデプロイ手順
- `scripts/deploy-memory-gw.rs` / `scripts/deploy-memory-gw.sh`
  — ゲートウェイのデプロイ手順

## サニタイズ方針

- 実ドメイン、個人を特定する情報、ローカルの絶対パス、秘密情報は
  含みません。置換が必要な箇所はプレースホルダ（`<owner>`、
  `your.example.com` 等）で表記しています。
- 導入時はプレースホルダを自身の値へ置換してください。秘密情報は
  コードに埋め込まず、環境変数や secret 管理に置いてください。
- `.env` 等の秘密ファイルはコミットしないでください。

## ライセンス

AGPL-3.0（GNU Affero General Public License v3.0）。
詳細は `LICENSE` を参照してください。
