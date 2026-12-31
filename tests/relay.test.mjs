// wrangler dev で動かした実物のリレーに WebSocket でつなぎ、仕様どおりに動くかを確かめる。
// 署名には、リレーとは別の実装（nostr-tools）を使う

import assert from "node:assert/strict";
import { globSync, readFileSync } from "node:fs";
import { after, before, test } from "node:test";
import { setTimeout as sleep } from "node:timers/promises";
import { finalizeEvent, generateSecretKey, getPublicKey } from "nostr-tools/pure";
import { openDatabase, startRelay } from "./harness.mjs";

const secret = generateSecretKey();
const owner = getPublicKey(secret);
const stranger = generateSecretKey();
const now = Math.floor(Date.now() / 1000);

const sign = (template, key = secret) =>
  // JSON を通して、nostr-tools が付ける検証済みの印（Symbol）を落とす
  JSON.parse(JSON.stringify(finalizeEvent({ kind: 1, tags: [], content: "", created_at: now, ...template }, key)));
const ids = (events) => events.map((e) => e.id);
const newestFirst = (events) =>
  events.toSorted((a, b) => b.created_at - a.created_at || (a.id < b.id ? -1 : 1));

let relay;
const clients = [];
async function connect() {
  const client = await relay.connect();
  clients.push(client);
  return client;
}
/** 全部を保存する。頻度の上限に当たらないよう、40件ごとに接続を分ける */
async function publishAll(events) {
  for (let i = 0; i < events.length; i += 40) {
    const client = await relay.connect();
    for (const event of events.slice(i, i + 40)) assert.deepEqual(await client.publish(event), [true, ""]);
    client.close();
  }
}
function rows(...eventIds) {
  const db = openDatabase(relay.dir);
  const get = db.prepare("SELECT status, status_changed_by AS by, raw FROM events WHERE id = ?");
  const result = eventIds.map((id) => get.get(id));
  db.close();
  return result;
}
const statuses = (...eventIds) => rows(...eventIds).map((r) => r?.status);

before(async () => (relay = await startRelay({ owner })));
after(() => relay?.stop());

test("NIP-11 の JSON と案内文を返す", async () => {
  const res = await fetch(relay.http, { headers: { Accept: "application/nostr+json" } });
  assert.equal(res.headers.get("access-control-allow-origin"), "*");
  const info = await res.json();
  assert.equal(info.pubkey, owner);
  assert.deepEqual(info.supported_nips, [1, 9, 11, 40, 70]);
  assert.match(info.version, /^\d+\.\d+\.\d+\+dev$/);
  assert.equal(info.limitation.restricted_writes, true);
  assert.equal(info.limitation.max_message_length, 1024 * 1024);
  assert.equal((await (await fetch(relay.http)).text()).trim().split("\n").length, 1);
  assert.equal((await fetch(new URL("/x", relay.http))).status, 404);
});

test("オーナーの正しいイベントは保存され、同じ内容が返る", async () => {
  const c = await connect();
  const event = sign({ content: '日本語と絵文字🎉と "引用" \n\\ \u2028', tags: [["t", "a", "b"], ["x"], ["empty", ""]] });
  assert.deepEqual(await c.publish(event), [true, ""]);
  assert.deepEqual(await c.query("q", { ids: [event.id] }), [event]);
});

test("他人の署名・壊れた署名・改ざんは拒否され、保存されない", async () => {
  const c = await connect();
  const base = sign({ content: "base" });
  const byStranger = sign({ content: "x" }, stranger);
  const cases = [
    [byStranger, /^restricted:/],
    [{ ...base, sig: sign({ content: "other" }).sig }, /^invalid:/],
    [{ ...base, content: "tampered" }, /^invalid:/],
    [{ ...base, id: "0".repeat(64) }, /^invalid:/],
    [{ ...byStranger, pubkey: owner }, /^invalid:/],
    [{ ...base, kind: "1" }, /^invalid:/],
    [sign({ tags: [["-"]] }), /^blocked:/],
    [sign({ kind: 62, tags: [["relay", "ALL_RELAYS"]] }), /^blocked:/],
    [sign({ created_at: now + 3600 }), /^invalid:/],
    [sign({ tags: [["expiration", String(now - 10)]] }), /^invalid:/],
  ];
  for (const [event, reason] of cases) {
    const [ok, message] = await c.publish(event);
    assert.equal(ok, false);
    assert.match(message, reason);
    assert.deepEqual(statuses(event.id), [undefined]);
  }
});

test("同じイベントの2回目は duplicate: になる", async () => {
  const c = await connect();
  const event = sign({ content: "twice" });
  assert.deepEqual(await c.publish(event), [true, ""]);
  const [ok, reason] = await c.publish(event);
  assert.equal(ok, true);
  assert.match(reason, /^duplicate:/);
  assert.equal((await c.query("q", { ids: [event.id] })).length, 1);
});

test("置き換え: どちらの順で送っても新しい版だけが返り、DB には両方が残る", async () => {
  const c = await connect();
  const check = async (template, filter, tie = false) => {
    const old = sign({ ...template, created_at: 1000, content: "old" });
    const next = sign({ ...template, created_at: tie ? 1000 : 1001, content: "new" });
    const [winner, loser] = tie ? newestFirst([old, next]) : [next, old];
    return { filter, winner, loser };
  };
  for (const [i, reversed] of [false, true].entries()) {
    for (const [j, tie] of [false, true].entries()) {
      // 組み合わせごとに kind を変えて、互いに影響しないようにする
      const n = i * 2 + j;
      const cases = [
        await check({ kind: [0, 3, 10002, 10003][n] }, { kinds: [[0, 3, 10002, 10003][n]] }, tie),
        await check({ kind: 30000, tags: [["d", `list${n}`]] }, { kinds: [30000], "#d": [`list${n}`] }, tie),
      ];
      for (const { filter, winner, loser } of cases) {
        for (const e of reversed ? [winner, loser] : [loser, winner]) assert.deepEqual(await c.publish(e), [true, ""]);
        assert.deepEqual(await c.query("q", filter), [winner]);
        const [w, l] = rows(winner.id, loser.id);
        assert.equal(w.status, "active");
        assert.deepEqual({ ...l, raw: JSON.parse(l.raw) }, { status: "replaced", by: winner.id, raw: loser });
      }
    }
  }
});

test("削除: どちらの順で送っても対象は返らず、DB には残る。kind 5 は返る", async () => {
  const c = await connect();
  for (const reversed of [false, true]) {
    const name = `article-${reversed}`;
    const note = sign({ content: `delete me ${reversed}` });
    const article = sign({ kind: 30023, tags: [["d", name]], created_at: 2000 });
    const deletion = sign({ kind: 5, created_at: 2000, tags: [["e", note.id], ["a", `30023:${owner}:${name}`]] });
    // 削除要求より後に書いた版は消えない
    const rewritten = sign({ kind: 30023, tags: [["d", name]], created_at: 2001 });
    const order = [note, article, deletion];
    for (const e of reversed ? order.toReversed() : order) assert.deepEqual(await c.publish(e), [true, ""]);
    assert.deepEqual(await c.query("q", { ids: [note.id, article.id, deletion.id] }), [deletion]);
    assert.deepEqual(statuses(note.id, article.id, deletion.id), ["deleted", "deleted", "active"]);
    assert.equal(rows(note.id)[0].by, deletion.id);
    await c.publish(rewritten);
    assert.deepEqual(await c.query("q", { kinds: [30023], "#d": [name] }), [rewritten]);
  }
});

test("削除: 最新版が消えても古い版は戻らず、kind 5 は消せない", async () => {
  const c = await connect();
  const address = (n) => [["d", `gone${n}`]];
  // 古い版が、最新版の削除より先に届くときと、後に届くとき
  for (const late of [false, true]) {
    const old = sign({ kind: 30001, tags: address(late), created_at: 100 });
    const latest = sign({ kind: 30001, tags: address(late), created_at: 200 });
    const deletion = sign({ kind: 5, tags: [["e", latest.id]] });
    for (const e of late ? [latest, deletion, old] : [old, deletion, latest]) await c.publish(e);
    assert.deepEqual(await c.query("q", { ids: [old.id, latest.id] }), []);
    assert.deepEqual(statuses(old.id, latest.id), ["replaced", "deleted"]);
    const again = sign({ kind: 5, tags: [["e", deletion.id]] });
    await c.publish(again);
    assert.deepEqual(statuses(deletion.id, again.id), ["active", "active"]);
  }
});

test("削除: 対象が100個を超える kind 5 も、どちらの順でも効く", async () => {
  const c = await connect();
  for (const reversed of [false, true]) {
    const note = sign({ content: `bulk ${reversed}` });
    const others = Array.from({ length: 150 }, (_, i) => ["e", i.toString(16).padStart(64, "0")]);
    const deletion = sign({ kind: 5, content: String(reversed), tags: [...others, ["e", note.id]] });
    for (const e of reversed ? [deletion, note] : [note, deletion]) assert.deepEqual(await c.publish(e), [true, ""]);
    assert.deepEqual(statuses(note.id), ["deleted"]);
    // tags 表に入れていないイベントも、タグで探せる
    assert.deepEqual(await c.query("q", { kinds: [5], "#e": [note.id] }), [deletion]);
  }
});

test("フィルタ: 空配列、limit、境界、OR、並び順", async () => {
  const c = await connect();
  const kind = 4242;
  const events = newestFirst([
    ...[10, 20, 20, 20, 30].map((at, i) => sign({ kind, created_at: at, content: String(i), tags: [["t", `t${i % 2}`], ["p", "x"]] })),
    sign({ kind: kind + 1, created_at: 20, tags: [["t", "t0"]] }),
  ]);
  await publishAll(events);
  const both = { kinds: [kind, kind + 1] };
  const expect = async (filters, expected, label) =>
    assert.deepEqual(ids(await c.query("q", ...[filters].flat())), ids(expected), label);
  const pick = (fn) => events.filter(fn);
  const tag = (e, value) => e.tags.some((t) => t[1] === value);

  await expect(both, events, "降順、同時刻なら id の昇順");
  for (const empty of [{ ids: [] }, { authors: [] }, { kinds: [] }, { "#t": [] }]) {
    await expect({ ...both, ...empty }, [], `空配列 ${JSON.stringify(empty)}`);
  }
  await expect({ ...both, limit: 0 }, [], "limit: 0");
  await expect({ ...both, limit: 3 }, events.slice(0, 3), "limit は新しい方から");
  await expect({ ...both, since: 20 }, pick((e) => e.created_at >= 20), "since はちょうどを含む");
  await expect({ ...both, until: 20 }, pick((e) => e.created_at <= 20), "until はちょうどを含む");
  await expect({ ...both, since: 20, until: 20 }, pick((e) => e.created_at === 20), "since = until");
  await expect({ ...both, since: 21, until: 29 }, [], "範囲に何もない");
  await expect({ ...both, authors: [getPublicKey(stranger)] }, [], "他人の authors");
  await expect({ ...both, "#t": ["t0"] }, pick((e) => tag(e, "t0")), "タグ");
  await expect({ ...both, "#t": ["t0", "t1"], limit: 4 }, events.slice(0, 4), "タグの複数の値");
  await expect({ "#t": ["t0"], "#p": ["x"] }, pick((e) => tag(e, "t0") && tag(e, "x")), "タグ同士は AND");
  await expect({ ids: [events[0].id, events[1].id], kinds: [events[0].kind], until: 29 }, 
    [events[1]].filter((e) => e.kind === events[0].kind), "ids とほかの条件も AND");
  await expect([{ kinds: [kind], since: 30 }, { kinds: [kind], until: 10 }, { kinds: [kind], until: 10 }],
    pick((e) => e.kind === kind && e.created_at !== 20), "フィルタ同士は OR で、重複しない");
});

test("REQ の誤りには CLOSED、読めないメッセージには NOTICE を返す", async () => {
  const c = await connect();
  await assert.rejects(c.query("q", { search: "x" }), /^Error: unsupported:/);
  await assert.rejects(c.query("q", { kinds: "1" }), /^Error: invalid:/);
  await assert.rejects(c.query("q"), /^Error: invalid:/);
  await assert.rejects(c.query("q", ...Array(11).fill({})), /^Error: invalid:/);
  await assert.rejects(c.query("x".repeat(65), {}), /^Error: invalid:/);
  for (const bad of ["not json", "{}", '["WHAT"]', '["EVENT"]', "x".repeat(1024 * 1024 + 1)]) {
    c.send(bad);
    assert.match((await c.next((m) => m[0] === "NOTICE"))[1], /^invalid:/);
  }
});

test("購読: 別の接続に新着が届き、CLOSE や置き換えの後は届かない", async () => {
  const [writer, reader] = [await connect(), await connect()];
  const kind = 5001;
  await reader.query("live", { kinds: [kind] });
  await reader.query("zero", { kinds: [kind], limit: 0 });
  await reader.query("other", { kinds: [kind + 1] });
  const first = sign({ kind, content: "1" });
  await writer.publish(first);
  assert.deepEqual(await reader.live("live"), first);
  assert.deepEqual(await reader.live("zero"), first);
  assert.ok(await reader.quiet("other"));

  // 保存しない ephemeral も届く
  const ephemeral = sign({ kind: 20001 });
  await reader.query("zero", { kinds: [20001] });
  assert.deepEqual(await writer.publish(ephemeral), [true, ""]);
  assert.deepEqual(await reader.live("zero"), ephemeral);
  assert.deepEqual(statuses(ephemeral.id), [undefined]);

  reader.send(["CLOSE", "live"]);
  await reader.query("fence", { ids: [] });
  // "zero" は、上の REQ で kind 20001 だけの購読に置き換わっている
  await writer.publish(sign({ kind, content: "2" }));
  assert.ok(await reader.quiet("live"));
  assert.ok(await reader.quiet("zero"));
});

test("購読: 削除済み・置き換え済みで届いたイベントは配信しない", async () => {
  const [writer, reader] = [await connect(), await connect()];
  await reader.query("live", { kinds: [1, 30002] });
  const note = sign({ content: "already deleted" });
  await writer.publish(sign({ kind: 5, tags: [["e", note.id]] }));
  await writer.publish(note);
  const [old, latest] = [1, 2].map((at) => sign({ kind: 30002, created_at: at }));
  await writer.publish(latest);
  await writer.publish(old);
  assert.deepEqual(await reader.live("live"), latest);
  assert.ok(await reader.quiet("live"));
});

test("期限の過ぎたイベントは返さない（NIP-40）", async () => {
  const c = await connect();
  const event = sign({ kind: 5002, tags: [["expiration", String(Math.floor(Date.now() / 1000) + 3)]] });
  await c.publish(event);
  assert.equal((await c.query("q", { kinds: [5002] })).length, 1);
  await sleep(4_000);
  assert.equal((await c.query("q", { kinds: [5002] })).length, 0);
  assert.deepEqual(statuses(event.id), ["active"]);
});

test("authors に1,000人を並べた REQ が動き、新着も届く", async () => {
  const [writer, reader] = [await connect(), await connect()];
  const authors = Array.from({ length: 999 }, (_, i) => i.toString(16).padStart(64, "0")).concat(owner);
  const kind = 5003;
  const stored = sign({ kind, content: "stored" });
  await writer.publish(stored);
  assert.deepEqual(await reader.query("follows", { authors, kinds: [kind] }), [stored]);
  const live = sign({ kind, content: "live" });
  await writer.publish(live);
  assert.deepEqual(await reader.live("follows"), live);
});

test("大きすぎる購読は、保存済みと EOSE を返してから、それだけを閉じる", async () => {
  const [writer, reader] = [await connect(), await connect()];
  const kind = 5004;
  const event = sign({ kind, tags: [["e", "f".repeat(64)]] });
  await writer.publish(event);
  await reader.query("small", { kinds: [kind] });
  const many = Array.from({ length: 1000 }, (_, i) => i.toString(16).padStart(64, "a")).concat("f".repeat(64));
  assert.deepEqual(await reader.query("large", { "#e": many }), [event]);
  assert.equal((await reader.next((m) => m[0] === "CLOSED" && m[1] === "large"))[2], "error: subscription too large");
  const live = sign({ kind, content: "live", tags: [["e", "f".repeat(64)]] });
  await writer.publish(live);
  assert.deepEqual(await reader.live("small"), live);
  assert.ok(await reader.quiet("large"));
});

test("上限: 購読数、limit、メッセージ頻度", async () => {
  const c = await connect();
  for (let i = 0; i < 20; i++) await c.query(`s${i}`, { ids: [] });
  await assert.rejects(c.query("s20", {}), /too many subscriptions/);
  await c.query("s0", { ids: [] }); // 同じ ID の置き換えは数えない

  const flood = await connect();
  for (let i = 0; i < 70; i++) flood.send(["REQ", `r${i}`, { ids: ["0".repeat(64)] }]);
  const limited = await flood.next((m) => m[0] === "CLOSED" && m[2].startsWith("rate-limited:"));
  assert.ok(Number(limited[1].slice(1)) >= 50, `50件までは通る: ${limited[1]}`);
  const event = sign({ content: "too fast" });
  assert.match((await flood.publish(event))[1], /^rate-limited:/);
  await sleep(1_500);
  assert.deepEqual(await flood.publish(event), [true, ""]);
});

test("limit の既定は500件", async () => {
  const events = Array.from({ length: 501 }, (_, i) => sign({ kind: 5005, created_at: 1000 + i }));
  await publishAll(events);
  const c = await connect();
  const expected = ids(events.toReversed().slice(0, 500));
  assert.deepEqual(ids(await c.query("q", { kinds: [5005] })), expected);
  assert.deepEqual(ids(await c.query("q", { kinds: [5005], limit: 9999 })), expected);
});

test("同時接続は100まで。切断すれば、また接続できる", async () => {
  for (const c of clients.splice(0)) c.close();
  await sleep(500);
  const open = [];
  for (let i = 0; i < 100; i++) open.push(await relay.connect());
  await assert.rejects(relay.connect());
  open.pop().close();
  await sleep(500);
  open.push(await relay.connect());
  for (const c of open) c.close();
  await sleep(500);
});

test("休止から復帰しても、attachment の購読に新着が届く", async () => {
  const starts = () => relay.log().match(/start: connections=\d+ subscriptions=\d+/g) ?? [];
  const reader = await connect();
  await reader.query("hibernated", { kinds: [5006] });
  const before = starts().length;
  await sleep(15_000); // workerd は、10秒ほど何も起きないと DO を休止する
  const event = sign({ kind: 5006 });
  await (await connect()).publish(event);
  assert.deepEqual(await reader.live("hibernated"), event);
  assert.equal(starts().length, before + 1, "メモリが消えて、作り直されている");
  assert.equal(starts().at(-1), "start: connections=1 subscriptions=1");
});

test("再起動してもイベントが残っている", async () => {
  const event = sign({ content: "survives" });
  await (await connect()).publish(event);
  await relay.stop();
  relay = await startRelay({ owner, dir: relay.dir });
  assert.deepEqual(await (await connect()).query("q", { ids: [event.id] }), [event]);
});

test("どの問い合わせも、索引で必要な行だけを読む", () => {
  const db = openDatabase(relay.dir);
  for (const file of globSync("src/sql/*.sql").toSorted()) {
    const sql = readFileSync(file, "utf8");
    // 値で計画は変わらないので、NULL のままでよい
    const plan = db.prepare(`EXPLAIN QUERY PLAN ${sql}`).all().map((r) => r.detail);
    console.log(`${file}: ${plan.join(" / ") || "（表を読まない）"}`);
    assert.ok(!plan.some((step) => /\bSCAN\b|TEMP B-TREE/.test(step)), `${file}: ${plan}`);
  }
  db.close();
});

test("content をログに出していない", () => {
  assert.doesNotMatch(relay.log(), /survives|too fast|delete me/);
});
