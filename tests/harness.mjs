// wrangler dev で実物のリレーを動かし、WebSocket でつなぐための道具

import { spawn } from "node:child_process";
import { globSync, mkdtempSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as sleep } from "node:timers/promises";

const TIMEOUT_MS = 15_000;

async function freePort() {
  const server = createServer().listen(0, "127.0.0.1");
  await new Promise((resolve) => server.once("listening", resolve));
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

/** リレーを動かす。dir を渡すと、そのデータを引き継いで動く（再起動のテスト） */
export async function startRelay({ owner, dir = mkdtempSync(join(tmpdir(), "nostr-relay-")) }) {
  const port = await freePort();
  // npx を挟むと、止めたときに workerd が残ることがあるので直接動かす
  const child = spawn(
    process.execPath,
    [
      "node_modules/wrangler/bin/wrangler.js", "dev",
      "--ip", "127.0.0.1", "--port", String(port), "--inspector-port", String(await freePort()),
      "--persist-to", dir, "--var", `OWNER_PUBKEY:${owner}`, "--show-interactive-dev-session=false",
    ],
    { env: { ...process.env, WRANGLER_SEND_METRICS: "false", CI: "1" }, stdio: ["ignore", "pipe", "pipe"] },
  );
  let log = "";
  child.stdout.on("data", (d) => (log += d));
  child.stderr.on("data", (d) => (log += d));
  const http = `http://127.0.0.1:${port}/`;
  for (let i = 0; ; i++) {
    if (child.exitCode !== null || i > 600) throw new Error(`wrangler dev が起動しない:\n${log}`);
    if (await fetch(http).then((r) => r.ok, () => false)) break;
    await sleep(200);
  }
  return {
    dir,
    http,
    log: () => log,
    connect: () => connect(`ws://127.0.0.1:${port}/`),
    stop: async () => {
      const exited = new Promise((resolve) => child.once("exit", resolve));
      child.kill("SIGTERM");
      await exited;
    },
  };
}

/** リレーの SQLite を読み取り専用で開く */
export function openDatabase(dir) {
  const files = globSync("**/*.sqlite", { cwd: dir }).map((f) => new DatabaseSync(join(dir, f), { readOnly: true }));
  const found = files.find((db) => db.prepare("SELECT 1 FROM sqlite_master WHERE name = 'events'").get());
  if (!found) throw new Error("events 表のある SQLite が見つからない");
  return found;
}

async function connect(url) {
  const ws = new WebSocket(url);
  const inbox = [];
  const waiting = [];
  ws.addEventListener("message", ({ data }) => {
    const message = JSON.parse(data);
    const index = waiting.findIndex((w) => w.match(message));
    if (index >= 0) waiting.splice(index, 1)[0].resolve(message);
    else inbox.push(message);
  });
  await new Promise((resolve, reject) => {
    ws.addEventListener("open", resolve, { once: true });
    ws.addEventListener("error", () => reject(new Error("接続できない")), { once: true });
  });

  const client = {
    ws,
    send: (message) => ws.send(typeof message === "string" ? message : JSON.stringify(message)),
    close: () => ws.close(),
    /** 条件に合うメッセージを1件待つ。届いていないものは TIMEOUT_MS で失敗にする */
    next(match) {
      const index = inbox.findIndex(match);
      if (index >= 0) return Promise.resolve(inbox.splice(index, 1)[0]);
      return new Promise((resolve, reject) => {
        const timer = setTimeout(
          () => reject(new Error(`メッセージが届かない。未処理: ${JSON.stringify(inbox).slice(0, 500)}`)),
          TIMEOUT_MS,
        );
        waiting.push({ match, resolve: (m) => (clearTimeout(timer), resolve(m)) });
      });
    },
    /** EVENT を送り、[成否, 理由] を返す */
    async publish(event) {
      client.send(["EVENT", event]);
      const [, , ok, reason] = await client.next((m) => m[0] === "OK" && m[1] === event.id);
      return [ok, reason];
    },
    /** REQ を送り、EOSE までに届いた保存済みのイベントを返す */
    async query(id, ...filters) {
      client.send(["REQ", id, ...filters]);
      const events = [];
      for (;;) {
        const m = await client.next((m) => m[1] === id && ["EVENT", "EOSE", "CLOSED"].includes(m[0]));
        if (m[0] === "CLOSED") throw new Error(m[2]);
        if (m[0] === "EOSE") return events;
        events.push(m[2]);
      }
    },
    /** 購読に新着が1件届くのを待つ */
    live: async (id) => (await client.next((m) => m[0] === "EVENT" && m[1] === id))[2],
    /** ここまでに送ったメッセージが処理され、購読に何も届いていないことを確かめる */
    async quiet(id) {
      client.send(["REQ", "fence", { ids: [] }]);
      await client.next((m) => m[0] === "EOSE" && m[1] === "fence");
      return !inbox.some((m) => m[0] === "EVENT" && m[1] === id);
    },
  };
  return client;
}
