// B-S1 probe server — static files + SSE tick stream + web-push sender.
// Usage: npm install && npm start, then expose via Tailscale Serve:
//   tailscale serve --bg --https=443 http://127.0.0.1:8790
// Open https://<your-mac>.<tailnet>.ts.net/ on the iPhone.

import { createServer } from "node:http";
import { readFile, writeFile, mkdir } from "node:fs/promises";
import { existsSync } from "node:fs";
import { extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import webpush from "web-push";

const ROOT = fileURLToPath(new URL(".", import.meta.url));
const PORT = Number(process.env.PORT || 8790);
const DATA_DIR = join(ROOT, ".probe-data");

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".json": "application/json",
  ".webmanifest": "application/manifest+json",
  ".png": "image/png",
  ".css": "text/css",
};

// --- VAPID keys: generate once, reuse across restarts ---
async function loadVapid() {
  await mkdir(DATA_DIR, { recursive: true });
  const f = join(DATA_DIR, "vapid.json");
  if (existsSync(f)) return JSON.parse(await readFile(f, "utf8"));
  const keys = webpush.generateVAPIDKeys();
  await writeFile(f, JSON.stringify(keys, null, 2));
  return keys;
}
const vapid = await loadVapid();
webpush.setVapidDetails("mailto:probe@example.invalid", vapid.publicKey, vapid.privateKey);

async function loadSubs() {
  const f = join(DATA_DIR, "subs.json");
  if (!existsSync(f)) return [];
  return JSON.parse(await readFile(f, "utf8"));
}
async function saveSubs(subs) {
  await writeFile(join(DATA_DIR, "subs.json"), JSON.stringify(subs, null, 2));
}

function sendJson(res, status, body) {
  res.writeHead(status, { "Content-Type": "application/json", "Cache-Control": "no-store" });
  res.end(JSON.stringify(body));
}

const server = createServer(async (req, res) => {
  const url = new URL(req.url, `http://${req.headers.host}`);

  // SSE tick stream — one event per second with a monotonically increasing cursor
  if (url.pathname === "/probe-events") {
    res.writeHead(200, {
      "Content-Type": "text/event-stream",
      "Cache-Control": "no-store",
      Connection: "keep-alive",
    });
    res.write("retry: 2000\n\n");
    let n = 0;
    const timer = setInterval(() => {
      n += 1;
      res.write(`data: ${JSON.stringify({ cursor: String(n), ts: Date.now() })}\n\n`);
    }, 1000);
    req.on("close", () => clearInterval(timer));
    return;
  }

  if (url.pathname === "/vapid-key") {
    return sendJson(res, 200, { publicKey: vapid.publicKey });
  }

  if (url.pathname === "/push-subscription" && req.method === "PUT") {
    let body = "";
    for await (const chunk of req) body += chunk;
    const sub = JSON.parse(body);
    const subs = await loadSubs();
    if (!subs.find((s) => s.endpoint === sub.endpoint)) {
      subs.push(sub);
      await saveSubs(subs);
    }
    return sendJson(res, 200, { ok: true });
  }

  // send a test push to all stored subscriptions
  if (url.pathname === "/send-test-push" && req.method === "POST") {
    const subs = await loadSubs();
    const results = [];
    for (const sub of subs) {
      try {
        await webpush.sendNotification(
          sub,
          JSON.stringify({ type: "task_done", sid: "probe-session", title: "探测推送 Probe Push", ts: Date.now() }),
        );
        results.push("ok");
      } catch (err) {
        results.push(`fail:${err.statusCode ?? err.message}`);
      }
    }
    return sendJson(res, 200, { sent: results.length, results });
  }

  // static files
  let path = normalize(decodeURIComponent(url.pathname));
  if (path === "/" || path === "\\") path = "/index.html";
  const file = join(ROOT, path);
  if (!file.startsWith(ROOT) || !existsSync(file) || file.includes(".probe-data")) {
    res.writeHead(404);
    return res.end("not found");
  }
  const content = await readFile(file);
  res.writeHead(200, {
    "Content-Type": MIME[extname(file)] ?? "application/octet-stream",
    "Cache-Control": file.endsWith("sw.js") ? "no-store" : "no-cache",
  });
  res.end(content);
});

server.listen(PORT, "0.0.0.0", () => {
  console.log(`probe server on http://0.0.0.0:${PORT}`);
  console.log(`VAPID public key: ${vapid.publicKey}`);
});
