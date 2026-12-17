/* RelayDesk mobile service worker.
 *
 * HARD RULES (per project brief):
 * - cache ONLY static assets (app shell, fonts, icons)
 * - NEVER cache /api/ responses — session content must not persist
 * - notification payloads contain type + title only, never content
 */

const VERSION = "rdm-v1";
const STATIC_CACHE = `${VERSION}-static`;

const PRECACHE = ["/", "/manifest.webmanifest"];

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches
      .open(STATIC_CACHE)
      .then((cache) => cache.addAll(PRECACHE))
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(keys.filter((k) => !k.startsWith(VERSION)).map((k) => caches.delete(k))),
      )
      .then(() => self.clients.claim()),
  );
});

function isApi(url) {
  return url.pathname.startsWith("/api/");
}

function isStaticAsset(url) {
  if (url.origin !== self.location.origin) return false;
  if (isApi(url)) return false;
  return (
    url.pathname.startsWith("/assets/") ||
    url.pathname.startsWith("/icons/") ||
    url.pathname.startsWith("/fonts/") ||
    url.pathname === "/manifest.webmanifest"
  );
}

self.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);

  // API: network only, never cached, no fallback synthesis.
  if (isApi(url)) return;

  // navigations: network-first, fall back to cached shell so the app opens
  // offline and renders its own offline state.
  if (event.request.mode === "navigate") {
    event.respondWith(
      fetch(event.request)
        .then((res) => {
          if (res.ok) {
            const copy = res.clone();
            caches.open(STATIC_CACHE).then((cache) => cache.put("/", copy));
          }
          return res;
        })
        .catch(async () => {
          const cache = await caches.open(STATIC_CACHE);
          const cached = (await cache.match("/")) || (await cache.match("/index.html"));
          return (
            cached ||
            new Response("<!doctype html><title>Offline</title><body>Offline</body>", {
              headers: { "Content-Type": "text/html" },
            })
          );
        }),
    );
    return;
  }

  // static assets: cache-first with background revalidation.
  if (isStaticAsset(url) && event.request.method === "GET") {
    event.respondWith(
      caches.open(STATIC_CACHE).then(async (cache) => {
        const cached = await cache.match(event.request);
        const network = fetch(event.request)
          .then((res) => {
            if (res.ok) cache.put(event.request, res.clone());
            return res;
          })
          .catch(() => undefined);
        return cached || (await network) || Response.error();
      }),
    );
    return;
  }
});

// ---------- push ----------

const TYPE_LABELS = {
  zh: { error: "出错", followup_done: "追问完成", task_done: "任务完成" },
  en: { error: "error", followup_done: "follow-up finished", task_done: "task finished" },
};

self.addEventListener("push", (event) => {
  if (!event.data) return;
  let payload;
  try {
    payload = event.data.json();
  } catch {
    return;
  }
  const lang = (self.navigator.language || "en").toLowerCase().startsWith("zh") ? "zh" : "en";
  const typeLabel = (TYPE_LABELS[lang] && TYPE_LABELS[lang][payload.type]) || payload.type || "";
  const title = payload.title || "RelayDesk";
  event.waitUntil(
    self.registration.showNotification(title, {
      body: typeLabel,
      tag: payload.sid ? `rdm-${payload.type}-${payload.sid}` : undefined,
      data: { url: payload.sid ? `/s/${encodeURIComponent(payload.sid)}` : "/" },
    }),
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const url = (event.notification.data && event.notification.data.url) || "/";
  event.waitUntil(
    self.clients.matchAll({ type: "window", includeUncontrolled: true }).then((clients) => {
      for (const client of clients) {
        if ("focus" in client) {
          client.focus();
          if ("navigate" in client) client.navigate(url);
          return undefined;
        }
      }
      return self.clients.openWindow(url);
    }),
  );
});
