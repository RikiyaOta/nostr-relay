// 本番の URL が、wrangler.jsonc と同じ公開鍵の NIP-11 を返すかを確かめる。
// 初回は独自ドメインの証明書ができるまで時間がかかるので、5分まで待つ

import { readFileSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";

const config = readFileSync("wrangler.jsonc", "utf8");
const url = `https://${config.match(/"pattern": "([^"]+)"/)[1]}/`;
const expected = config.match(/"OWNER_PUBKEY": "([0-9a-f]{64})"/)[1];
console.log(`URL: ${url}\n期待する pubkey: ${expected}`);

const deadline = Date.now() + 5 * 60_000;
for (;;) {
  let result;
  try {
    const res = await fetch(url, { headers: { Accept: "application/nostr+json" } });
    result = `${res.status} ${await res.text()}`;
    if (res.status === 200 && JSON.parse(result.slice(4)).pubkey === expected) {
      console.log(`実際の応答: ${result}`);
      break;
    }
  } catch (error) {
    result = String(error.cause ?? error);
  }
  console.log(`まだ期待どおりでない: ${result.slice(0, 300)}`);
  if (Date.now() > deadline) process.exit(1);
  await sleep(10_000);
}
