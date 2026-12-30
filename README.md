# nostr-relay

自分の Nostr イベントを保管する、自分専用リレー。Rust で書き、Cloudflare Workers + Durable Objects の無料プランだけで動かす。

- 公開先: `wss://relay.rikiyaota.kyoto`
- 書き込めるのはオーナーの署名があるイベントだけ。読み取りは誰でもできる

```
クライアント ──wss──> Worker（入口） ──> Durable Object "main"（1個だけ）
                       └ NIP-11 / 案内文      ├ WebSocket（Hibernation API）
                                              └ SQLite（イベントの保存）
```

## 開発

```sh
mise install
npm ci
cargo test --locked   # ロジックだけのテスト
npm test              # wrangler dev で動かした実物につなぐテスト
npx wrangler dev      # 手元で動かす
```

main に入ると、GitHub Actions がデプロイする。Worker・Durable Object・独自ドメインは `wrangler.jsonc` で、リポジトリと鍵は [platform](https://github.com/RikiyaOta/platform) で管理している。

## ツールの固定

- Rust、Node.js、`worker-build`、`wasm-bindgen`、`wasm-opt` は `mise.toml` と `mise.lock`、`wrangler` は `package-lock.json` で固定する。
- `worker-build` は、何もしなければ `wasm-bindgen` と `wasm-opt` をチェックサムなしでダウンロードする。`mise.toml` の `[env]` で、mise が入れたものを使わせている。
