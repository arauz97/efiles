// Efiles · Gestor de descargas — envía las descargas del navegador a Efiles.
// Funciona igual en Firefox y en navegadores basados en Chromium.
const api = typeof browser !== "undefined" ? browser : chrome;
const HOST = "org.efiles.downloader";
const MENU_ID = "efiles-download-link";

let enabled = true;
// Descargas que Efiles no pudo recoger y que el navegador debe completar él mismo.
const passthrough = new Set();

// Firefox y Chrome (MV3) devuelven promesas en todas estas funciones.
function call(fn, ...args) {
  try {
    return Promise.resolve(fn(...args));
  } catch (e) {
    return Promise.reject(e);
  }
}

async function cookiesFor(url) {
  try {
    const list = await call(api.cookies.getAll.bind(api.cookies), { url });
    return list.map((c) => `${c.name}=${c.value}`).join("; ");
  } catch (_) {
    return "";
  }
}

async function sendToEfiles(info) {
  const msg = {
    url: info.url,
    referrer: info.referrer || "",
    cookie: await cookiesFor(info.url),
    userAgent: navigator.userAgent,
    filename: info.filename || "",
  };
  return call(api.runtime.sendNativeMessage.bind(api.runtime), HOST, msg);
}

function setBadge() {
  try {
    (api.action || api.browserAction).setBadgeText({ text: enabled ? "" : "off" });
    (api.action || api.browserAction).setTitle({ title: enabled ? "Efiles: recogiendo descargas (clic para desactivar)" : "Efiles: desactivado (clic para activar)" });
  } catch (_) {}
}

api.downloads.onCreated.addListener(async (item) => {
  try {
    if (!enabled || item.incognito) return;
    const url = item.finalUrl || item.url;
    if (!/^https?:\/\//i.test(url)) return; // blob:, data:, file:… los gestiona el navegador
    if (passthrough.delete(item.url)) return;
    const reply = await sendToEfiles({ url, referrer: item.referrer });
    if (reply && reply.ok) {
      try { await call(api.downloads.cancel.bind(api.downloads), item.id); } catch (_) {}
      try { await call(api.downloads.erase.bind(api.downloads), { id: item.id }); } catch (_) {}
    }
  } catch (_) {
    // Efiles no está instalado o no responde: el navegador sigue con su descarga normal.
  }
});

async function ensureMenu() {
  try {
    const menus = api.contextMenus || api.menus;
    await menus.removeAll();
    menus.create({
      id: MENU_ID,
      title: "Descargar con Efiles",
      contexts: ["link", "image", "video", "audio"],
    });
  } catch (_) {}
}

(api.contextMenus || api.menus || { onClicked: { addListener() {} } }).onClicked.addListener(async (info, tab) => {
  if (info.menuItemId !== MENU_ID) return;
  const url = info.linkUrl || info.srcUrl;
  if (!url || !/^https?:\/\//i.test(url)) return;
  try {
    await sendToEfiles({ url, referrer: info.pageUrl || (tab && tab.url) || "" });
  } catch (_) {}
});

(api.action || api.browserAction).onClicked.addListener(async () => {
  enabled = !enabled;
  try { await api.storage.local.set({ enabled }); } catch (_) {}
  setBadge();
});

api.runtime.onInstalled.addListener(ensureMenu);
if (api.runtime.onStartup) api.runtime.onStartup.addListener(ensureMenu);

(async () => {
  try {
    const v = await api.storage.local.get("enabled");
    if (v && v.enabled === false) enabled = false;
  } catch (_) {}
  setBadge();
})();
