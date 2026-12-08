// Rajada: entrega os downloads do navegador ao app pela ponte nativa.
// Só fala com o Rajada instalado no computador; nada vai para a internet.

const api = globalThis.browser ?? globalThis.chrome;
const HOST = "app.rajada.ponte";
const MENU_ID = "rajada-baixar";
const AMARELO = "#FFD60A";
// O Chrome novo também tem `browser`; só o Firefox tem `runtime.getBrowserInfo`.
const IS_FIREFOX = typeof api.runtime?.getBrowserInfo === "function";
/** Por quanto tempo lembramos que um endereço veio de um formulário (POST). */
const POST_MEMORY_MS = 2 * 60 * 1000;
/** O mesmo endereço entregue de novo neste intervalo é ignorado (clique duplo, recarga). */
const REPEAT_WINDOW_MS = 10 * 1000;
/** Vídeos lembrados por aba (os mais recentes). */
const MAX_VIDEOS_PER_TAB = 8;
/** Tipos de conteúdo de uma lista de vídeo HLS. */
const HLS_TYPES = ["application/vnd.apple.mpegurl", "application/x-mpegurl", "audio/mpegurl", "audio/x-mpegurl"];

// ---------- Estado em memória (o service worker pode ser reiniciado; nada aqui é essencial) ----------

let enabled = true;
const enabledReady = api.storage.local
  .get("ativo")
  .then(({ ativo = true }) => (enabled = ativo))
  .catch(() => (enabled = true));
api.storage.onChanged.addListener((changes, area) => {
  if (area === "local" && "ativo" in changes) enabled = changes.ativo.newValue ?? true;
});

const postedUrls = new Map(); // url -> quando
const recentlySent = new Map(); // url -> quando
const handledIds = new Set();

function rememberFor(map, key, windowMs) {
  const now = Date.now();
  for (const [k, at] of map) if (now - at > windowMs) map.delete(k);
  map.set(key, now);
}

function seenWithin(map, key, windowMs) {
  const at = map.get(key);
  return at !== undefined && Date.now() - at <= windowMs;
}

// Downloads que vêm de formulário (POST) não podem ser pedidos de novo pelo Rajada:
// ficam com o navegador. Página nova na aba: esquece os vídeos da anterior.
api.webRequest.onBeforeRequest.addListener(
  (details) => {
    if (details.method === "POST") rememberFor(postedUrls, details.url, POST_MEMORY_MS);
    if (details.type === "main_frame" && details.tabId >= 0) forgetVideos(details.tabId);
  },
  { urls: ["<all_urls>"], types: ["main_frame", "sub_frame"] },
);

// ---------- Utilidades ----------

async function remember(ok, detail) {
  try {
    await api.storage.local.set({ ultimo: { ok, detalhe: detail, quando: Date.now() } });
    await api.action.setBadgeText({ text: ok ? "" : "!" });
    if (!ok) await api.action.setBadgeBackgroundColor({ color: AMARELO });
  } catch {
    // sem onde mostrar; não atrapalha o download
  }
}

function isWebAddress(url) {
  return typeof url === "string" && /^https?:\/\//i.test(url);
}

/** Endereço sem `?…`/`#…`: não guardamos nem mostramos tokens de acesso. */
function withoutQuery(url) {
  return String(url).split(/[?#]/)[0];
}

function baseName(path) {
  if (!path) return undefined;
  return path.split(/[\\/]/).pop() || undefined;
}

/** Cookies do site do arquivo, para downloads que exigem login. */
async function cookieHeader(url, storeId) {
  const base = { url };
  if (storeId) base.storeId = storeId;
  // Do mais completo ao mais simples: cada navegador recusa os campos que não conhece.
  // No Firefox com isolamento por site, `firstPartyDomain` é obrigatório.
  const variants = IS_FIREFOX ? [{ ...base, firstPartyDomain: null }, base] : [base];
  const attempts = variants.flatMap((v) => [{ ...v, partitionKey: {} }, v]);
  for (const query of attempts) {
    try {
      const cookies = await api.cookies.getAll(query);
      return cookies.map((c) => `${c.name}=${c.value}`).join("; ") || undefined;
    } catch {
      // campo não suportado por este navegador: tenta a forma seguinte
    }
  }
  await remember(false, "Não consegui ler os cookies do site; downloads com login podem falhar.");
  return undefined;
}

/** "Site" aproximado (domínio principal), para não mandar cookies quando outro site puxou o link. */
function siteOf(url) {
  try {
    const labels = new URL(url).hostname.split(".");
    const short = labels.length > 2 && labels.at(-2).length <= 3; // ex.: exemplo.com.br, exemplo.co.uk
    return labels.slice(short ? -3 : -2).join(".");
  } catch {
    return "";
  }
}

function sameSite(url, referrer) {
  return !isWebAddress(referrer) || siteOf(url) === siteOf(referrer);
}

async function sendToRajada(url, referrer, fileName, storeId, video = false) {
  const message = {
    tipo: "baixar",
    url,
    nome: fileName,
    video: video || undefined,
    origem: isWebAddress(referrer) ? referrer : undefined,
    // Link vindo de outro site: sem cookies (o navegador também não mandaria os protegidos).
    cookie: sameSite(url, referrer) ? await cookieHeader(url, storeId) : undefined,
    navegador: navigator.userAgent,
  };
  try {
    const reply = await api.runtime.sendNativeMessage(HOST, message);
    return reply ?? { ok: false, erro: "O Rajada não respondeu." };
  } catch (error) {
    return { ok: false, erro: `Rajada não encontrado. Ele está instalado? (${error?.message ?? error})` };
  }
}

// ---------- Captura dos downloads ----------

/** Downloads pausados por nós e ainda não resolvidos: retomados se o worker reiniciar. */
async function markPaused(id, paused) {
  try {
    const { pausados = [] } = await api.storage.session.get("pausados");
    const next = paused ? [...new Set([...pausados, id])] : pausados.filter((x) => x !== id);
    await api.storage.session.set({ pausados: next });
  } catch {
    // storage.session indisponível: segue sem a rede de segurança
  }
}

function shouldTakeOver(item, url) {
  if (!isWebAddress(url) || item.state !== "in_progress") return false;
  if (item.incognito) return false; // janela anônima: fica com o navegador
  if (seenWithin(postedUrls, url, POST_MEMORY_MS) || seenWithin(postedUrls, item.url, POST_MEMORY_MS)) return false;
  return !handledIds.has(item.id);
}

/**
 * Download começou no navegador: pausa, entrega ao Rajada e só cancela se ele aceitou.
 * Qualquer outro desfecho retoma o download no navegador.
 */
async function takeOver(item) {
  await enabledReady;
  const url = item.finalUrl || item.url;
  if (!enabled || !shouldTakeOver(item, url)) return;
  handledIds.add(item.id);
  if (seenWithin(recentlySent, url, REPEAT_WINDOW_MS)) return; // já entregue há pouco: deixa com o navegador
  try {
    await api.downloads.pause(item.id);
  } catch {
    return; // já terminou ou não dá para pausar
  }
  await markPaused(item.id, true);
  let handedOver = false;
  try {
    const reply = await sendToRajada(url, item.referrer, baseName(item.filename), item.cookieStoreId);
    if (reply.ok) {
      handedOver = true;
      rememberFor(recentlySent, url, REPEAT_WINDOW_MS);
      await api.downloads.cancel(item.id).catch(() => {});
      await api.downloads.erase({ id: item.id }).catch(() => {});
      await remember(true, baseName(item.filename) ?? withoutQuery(url));
    } else {
      await remember(false, reply.erro);
    }
  } finally {
    if (!handedOver) await api.downloads.resume(item.id).catch(() => {});
    await markPaused(item.id, false);
  }
}

async function resumeForgotten() {
  try {
    const { pausados = [] } = await api.storage.session.get("pausados");
    for (const id of pausados) await api.downloads.resume(id).catch(() => {});
    await api.storage.session.set({ pausados: [] });
  } catch {
    // nada a retomar
  }
}

api.downloads.onCreated.addListener((item) => {
  takeOver(item).catch((error) => remember(false, String(error)));
});

// ---------- Menu do botão direito ----------

async function createMenu() {
  await api.contextMenus.removeAll();
  api.contextMenus.create({ id: MENU_ID, title: "Baixar com o Rajada", contexts: ["link", "video", "audio"] });
}

api.runtime.onInstalled.addListener(() => {
  createMenu().catch(() => {});
  resumeForgotten();
});
api.runtime.onStartup.addListener(resumeForgotten);
resumeForgotten();

api.contextMenus.onClicked.addListener((info, tab) => {
  if (info.menuItemId !== MENU_ID) return;
  const url = info.linkUrl || info.srcUrl;
  if (!isWebAddress(url)) {
    remember(false, "Esse link não é um endereço de arquivo (http ou https).");
    return;
  }
  sendToRajada(url, info.pageUrl || tab?.url, undefined, tab?.cookieStoreId)
    .then((reply) => remember(reply.ok, reply.ok ? withoutQuery(url) : reply.erro))
    .catch((error) => remember(false, String(error)));
});

// ---------- Vídeos da página (listas HLS .m3u8 pedidas pelo player) ----------

const videosByTab = new Map(); // tabId -> [{ url, quando }]
const videosReady = api.storage.session
  .get("videos")
  .then(({ videos = {} }) => {
    for (const [tab, list] of Object.entries(videos)) videosByTab.set(Number(tab), list);
  })
  .catch(() => {});

function saveVideos() {
  api.storage.session.set({ videos: Object.fromEntries(videosByTab) }).catch(() => {});
}

function showVideoCount(tabId) {
  const count = videosByTab.get(tabId)?.length ?? 0;
  api.action.setBadgeText({ tabId, text: count ? String(count) : "" }).catch(() => {});
  if (count) api.action.setBadgeBackgroundColor({ tabId, color: AMARELO }).catch(() => {});
}

function forgetVideos(tabId) {
  if (!videosByTab.delete(tabId)) return;
  saveVideos();
  showVideoCount(tabId);
}

function isHlsResponse(details) {
  if (/\.m3u8$/i.test(withoutQuery(details.url))) return true;
  const type = details.responseHeaders?.find((h) => h.name.toLowerCase() === "content-type")?.value ?? "";
  return HLS_TYPES.some((t) => type.toLowerCase().startsWith(t));
}

api.webRequest.onHeadersReceived.addListener(
  (details) => {
    if (details.tabId < 0 || details.statusCode >= 400 || !isWebAddress(details.url) || !isHlsResponse(details)) return;
    videosReady.then(() => {
      const list = videosByTab.get(details.tabId) ?? [];
      if (list.some((v) => v.url === details.url)) return;
      videosByTab.set(details.tabId, [...list, { url: details.url, quando: Date.now() }].slice(-MAX_VIDEOS_PER_TAB));
      saveVideos();
      showVideoCount(details.tabId);
    });
  },
  { urls: ["<all_urls>"], types: ["xmlhttprequest", "media", "other"] },
  ["responseHeaders"],
);

api.tabs.onRemoved.addListener((tabId) => forgetVideos(tabId));

/** Nome do arquivo a partir do título da aba (sem caracteres proibidos no Windows). */
function nameFromTitle(title) {
  const clean = String(title ?? "").replace(/[\\/:*?"<>|\u0000-\u001f]/g, " ").replace(/\s+/g, " ").trim();
  return clean ? clean.slice(0, 120) : undefined;
}

async function sendVideo(message) {
  const tab = await api.tabs.get(message.tabId).catch(() => null);
  const reply = await sendToRajada(message.url, tab?.url, nameFromTitle(tab?.title), tab?.cookieStoreId, true);
  await remember(reply.ok, reply.ok ? nameFromTitle(tab?.title) ?? withoutQuery(message.url) : reply.erro);
  return reply;
}

// ---------- Janelinha ----------

api.runtime.onMessage.addListener((message, _sender, respond) => {
  if (message?.tipo === "videos") {
    videosReady.then(() => respond({ videos: videosByTab.get(message.tabId) ?? [] }));
    return true;
  }
  if (message?.tipo === "baixar-video" && isWebAddress(message.url)) {
    sendVideo(message)
      .then(respond)
      .catch((error) => respond({ ok: false, erro: String(error?.message ?? error) }));
    return true;
  }
  if (message?.tipo !== "ping") return false;
  api.action.setBadgeText({ text: "" }).catch(() => {});
  api.runtime
    .sendNativeMessage(HOST, { tipo: "ping" })
    .then((reply) => respond({ ok: Boolean(reply?.ok), versao: reply?.versao }))
    .catch((error) => respond({ ok: false, erro: String(error?.message ?? error) }));
  return true;
});
