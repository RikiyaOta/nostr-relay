// 本番の URL の NIP-11 が、wrangler.jsonc と同じ公開鍵と、デプロイしたコミット（GITHUB_SHA）を返すかを確かめる。
// コミットを見ないと、反映前の古い版の応答でも成功してしまう。
// 初回は独自ドメインの証明書ができるまで時間がかかるので、5分まで待つ

import { readFileSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";

const config = readFileSync("wrangler.jsonc", "utf8");
const url = `https://${config.match(/"pattern": "([^"]+)"/)[1]}/`;
const expected = config.match(/"OWNER_PUBKEY": "([0-9a-f]{64})"/)[1];
const commit = process.env.GITHUB_SHA;
if (!commit) throw new Error("GITHUB_SHA がない");
console.log(`URL: ${url}\n期待する pubkey: ${expected}\n期待するコミット: ${commit}`);

const deadline = Date.now() + 5 * 60_000;
for (;;) {
  let result;
  try {
    const res = await fetch(url, { headers: { Accept: "application/nostr+json" } });
    result = `${res.status} ${await res.text()}`;
    const info = res.status === 200 ? JSON.parse(result.slice(4)) : {};
    if (info.pubkey === expected && info.version?.endsWith(`+${commit}`)) {
      console.log(`実際の応答: ${result}`);
      break;
    }
  } catch (error) {
    result = String(error.cause ?? error);
  }
  console.log(`まだ期待どおりでない: ${result.slice(0, 1000)}`);
  if (Date.now() > deadline) process.exit(1);
  await sleep(10_000);
}
