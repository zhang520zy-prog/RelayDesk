/* probe page logic — plain JS, no build step */
/* eslint-disable no-undef */

function log(id, msg) {
  const el = document.getElementById(id);
  el.textContent = `[${new Date().toLocaleTimeString()}] ${msg}\n` + el.textContent.split("\n").slice(0, 30).join("\n");
}

document.getElementById("ua").textContent = navigator.userAgent.slice(0, 120);
const standalone = window.navigator.standalone === true || window.matchMedia("(display-mode: standalone)").matches;
document.getElementById("standalone").textContent = standalone ? "是（主屏应用）" : "否（浏览器）";
document.getElementById("standalone").className = standalone ? "ok" : "warn";
const params = new URLSearchParams(location.search);
document.getElementById("srcref").textContent = params.get("from") || params.get("src") || "(无)";
const m = navigator.userAgent.match(/OS (\d+)_(\d+)/);
document.getElementById("iosver").textContent = m ? `iOS ${m[1]}.${m[2]}` : "非 iOS 或未识别";

async function regSW() {
  try {
    const reg = await navigator.serviceWorker.register("/sw.js");
    log("swlog", `注册成功 scope=${reg.scope}`);
  } catch (err) {
    log("swlog", `注册失败: ${err.message}`);
  }
}

function writeStorage() {
  const v = `probe-${Date.now()}`;
  try {
    localStorage.setItem("probe-value", v);
    log("storagelog", `localStorage 写入: ${v}`);
  } catch (e) {
    log("storagelog", `localStorage 写入失败: ${e.message}`);
  }
  document.cookie = `probe-cookie=${v}; path=/; max-age=86400; SameSite=Strict`;
  log("storagelog", `cookie 写入: ${v}`);
}

function readStorage() {
  let ls = "(空)";
  try { ls = localStorage.getItem("probe-value") || "(空)"; } catch (e) { ls = `读取失败:${e.message}`; }
  const ck = (document.cookie.match(/probe-cookie=([^;]+)/) || [])[1] || "(空)";
  log("storagelog", `读取 → localStorage=${ls} | cookie=${ck}`);
}

async function subscribePush() {
  try {
    const perm = await Notification.requestPermission();
    log("pushlog", `权限结果: ${perm}`);
    if (perm !== "granted") return;
    const reg = await navigator.serviceWorker.ready;
    const key = await (await fetch("/vapid-key")).json();
    const padding = "=".repeat((4 - (key.publicKey.length % 4)) % 4);
    const b64 = (key.publicKey + padding).replace(/-/g, "+").replace(/_/g, "/");
    const raw = atob(b64);
    const appKey = new Uint8Array([...raw].map((c) => c.charCodeAt(0)));
    const sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: appKey });
    await fetch("/push-subscription", { method: "PUT", body: JSON.stringify(sub.toJSON()) });
    log("pushlog", "订阅成功并已上报服务器");
  } catch (err) {
    log("pushlog", `订阅失败: ${err.message}`);
  }
}

async function sendTestPush() {
  try {
    const res = await (await fetch("/send-test-push", { method: "POST" })).json();
    log("pushlog", `发送结果: ${JSON.stringify(res.results)}`);
  } catch (err) {
    log("pushlog", `发送失败: ${err.message}`);
  }
}

let sseSource = null;
let lastCursor = 0;
let gaps = 0;
function startSSE() {
  stopSSE();
  const since = lastCursor ? `?since=${lastCursor}` : "";
  sseSource = new EventSource(`/probe-events${since}`);
  sseSource.onopen = () => log("sselog", "连接打开");
  sseSource.onerror = () => log("sselog", "连接错误/断开（浏览器会自动重连）");
  sseSource.onmessage = (e) => {
    const data = JSON.parse(e.data);
    const cursor = Number(data.cursor);
    if (lastCursor && cursor !== lastCursor + 1) {
      gaps += 1;
      log("sselog", `⚠ 游标跳号: ${lastCursor} → ${cursor}（累计 ${gaps} 次）`);
    }
    lastCursor = cursor;
    log("sselog", `事件 cursor=${cursor}`);
  };
}
function stopSSE() {
  if (sseSource) { sseSource.close(); sseSource = null; log("sselog", "已手动断开"); }
}

// record visibility/foreground transitions for the SSE analysis
document.addEventListener("visibilitychange", () => {
  log("sselog", `页面 ${document.visibilityState === "visible" ? "回到前台" : "进入后台"}`);
});
