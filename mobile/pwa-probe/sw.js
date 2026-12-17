// probe service worker — push receipt + notification click test only
self.addEventListener("install", (e) => e.waitUntil(self.skipWaiting()));
self.addEventListener("activate", (e) => e.waitUntil(self.clients.claim()));

self.addEventListener("push", (event) => {
  if (!event.data) return;
  let payload;
  try { payload = event.data.json(); } catch { payload = { title: event.data.text() }; }
  event.waitUntil(
    self.registration.showNotification(payload.title || "probe", {
      body: `type=${payload.type ?? "?"} ts=${payload.ts ?? "?"}`,
      data: { url: "/?from=notification" },
    }),
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  event.waitUntil(self.clients.openWindow(event.notification.data?.url || "/"));
});
