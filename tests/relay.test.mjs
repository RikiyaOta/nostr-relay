// wrangler dev で動かした実物のリレーを確かめる。先に npm run build は要らない（wrangler dev がビルドする）

import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { finalizeEvent, generateSecretKey, getPublicKey } from "nostr-tools/pure";
import { startRelay } from "./harness.mjs";

const secret = generateSecretKey();
const owner = getPublicKey(secret);
const now = () => Math.floor(Date.now() / 1000);
const sign = (template, key = secret) =>
  // JSON を通して、nostr-tools が付ける検証済みの印（Symbol）を落とす
  JSON.parse(JSON.stringify(finalizeEvent({ kind: 1, tags: [], content: "", created_at: now(), ...template }, key)));

let relay;
before(async () => (relay = await startRelay({ owner })));
after(() => relay?.stop());

test("NIP-11 の JSON を CORS ヘッダー付きで返す", async () => {
  const res = await fetch(relay.http, { headers: { Accept: "application/nostr+json" } });
  assert.equal(res.status, 200);
  assert.equal(res.headers.get("access-control-allow-origin"), "*");
  assert.equal((await res.json()).pubkey, owner);
});

test("ふつうの GET には案内文、/ 以外は 404 を返す", async () => {
  const res = await fetch(relay.http);
  assert.equal((await res.text()).trim().split("\n").length, 1);
  assert.equal((await fetch(new URL("/x", relay.http))).status, 404);
});

test("Wasm の中で署名を検証する", async () => {
  const client = await relay.connect();
  const event = sign({ content: "hello" });
  assert.match((await client.publish(event))[1], /^error: this relay does not store/);
  assert.match((await client.publish({ ...event, content: "tampered" }))[1], /^invalid:/);
  const forged = { ...event, sig: sign({ content: "other" }).sig };
  assert.match((await client.publish(forged))[1], /^invalid:/);
  client.close();
});
