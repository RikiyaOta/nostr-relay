# AI エージェント向けルール

自分（オーナー1人）の Nostr イベントを保管するリレー。Rust で書き、Cloudflare Workers と Durable Objects の無料プランだけで動かす。

作業の前に、[README](README.md) と、インフラの土台を管理している platform リポジトリの [AGENTS.md](https://github.com/RikiyaOta/platform/blob/main/AGENTS.md) を読むこと。

## 絶対に守ること

- **公開リポジトリなので、秘密や個人情報をコミットしない。** コード、PR、Actions のログはすべて誰でも見られる。
- **nsec（秘密鍵）を扱わない。** Worker 用のシークレットも作らない。テストの鍵は、その場で作る。
- **イベントを物理削除するコードを書かない。** 置き換えや削除要求では、`status` を変えて配信を止めるだけにする。
- **DO クラス `Relay` の削除・改名と、オブジェクト名 `main` の変更をしない。** データが消えるか、見えなくなる。必要なら作業を止めて、オーナーに聞く。
- **Cloudflare Access をかけない。** 一般の Nostr クライアントが接続できなくなる。
- **イベントの `content` と接続元 IP をログに出さない。** 出してよいのは id、kind、件数、エラーの種類まで。
- **Workers Paid が必要な機能を使わない。**
- **仕様どおりに作れないとわかったら、勝手に変えない。** 理由と代案をオーナーに示して止まる。

## ツールと依存

- ツールは mise で管理する。`mise.toml` に正確な版を書き、変えたら `mise lock --platform linux-x64` で `mise.lock` を更新する。`rust-toolchain.toml` は置かない。
- `mise.toml` の `wasm-bindgen` は、`Cargo.lock` の `wasm-bindgen` と同じ版にする。
- **公開から3日たっていない版は使わない。** mise の設定が効かないもの（推移的な依存を含むクレートと npm パッケージ、action）も、公開日を確かめて同じ基準にする。npm は `npm install --before=<3日前の日付>` で入れる。
- cargo は `--locked` を付けて動かす。
- action はタグで書き、`gh actions-lock` で `.github/workflows/actions.lock` を更新する。中身を自分で考えて書き換えない。
- `gh actions-lock` を実行できない環境（web 版の Claude Code など）では、ワークフローの変更を PR に push する。CI の `actions-lock` が公式ツールで生成してログに出すので、その中身を変えずにコミットし、ログの SHA-256 と同じことを確かめる。
- 鍵を使う `deploy` では、GitHub Actions のキャッシュを使わない。

## 作業の進め方

- `.github/` を変更する場合は、PR の説明の冒頭でそのことを明記する。
- 依存や action を追加する場合は、PR の説明で理由を書く。
- 1つの PR では1つの目的だけを扱う。
