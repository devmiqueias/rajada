// Janelinha da extensão: mostra se o Rajada está ligado e liga/desliga a captura.

const api = globalThis.browser ?? globalThis.chrome;
const $ = (selector) => document.querySelector(selector);

function showConnection(reply) {
  const ok = Boolean(reply?.ok);
  $("#estado").dataset.estado = ok ? "ok" : "ausente";
  $("#estado-texto").textContent = ok ? "Ligado ao Rajada" : "Rajada não encontrado";
  $("#estado-ajuda").hidden = ok;
}

function showLast(last, isError = !last?.ok) {
  if (!last) return;
  const box = $("#ultimo");
  const when = last.quando
    ? `${new Date(last.quando).toLocaleTimeString("pt-BR", { hour: "2-digit", minute: "2-digit" })} · `
    : "";
  box.textContent = last.ok ? `${when}enviado ao Rajada: ${last.detalhe}` : `${when}${last.detalhe}`;
  box.classList.toggle("is-erro", isError);
  box.hidden = false;
}

function showProblem(message) {
  showLast({ ok: false, detalhe: message });
}

// O botão funciona desde o primeiro clique, antes de terminar de carregar.
const toggle = $("#ativo");
toggle.addEventListener("change", () => {
  api.storage.local.set({ ativo: toggle.checked }).catch(() => showProblem("Não consegui guardar a escolha."));
});

api.storage.onChanged.addListener((changes, area) => {
  if (area !== "local") return;
  if ("ativo" in changes) toggle.checked = changes.ativo.newValue ?? true;
  if ("ultimo" in changes) showLast(changes.ultimo.newValue);
});

// ---------- Vídeos da página ----------

/** Tempo máximo para ler uma lista de vídeo e saber se é live. */
const PEEK_TIMEOUT_MS = 4000;

/** Lê a lista: master (qualidades) ou de pedaços; live quando não tem fim. */
async function peek(url) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), PEEK_TIMEOUT_MS);
  try {
    const text = await (await fetch(url, { credentials: "include", signal: controller.signal })).text();
    if (!text.trimStart().startsWith("#EXTM3U")) return { invalid: true };
    const lines = text.split(/\r?\n/).map((l) => l.trim());
    if (lines.some((l) => l.startsWith("#EXT-X-STREAM-INF"))) {
      const variants = lines.filter((l, i) => l && !l.startsWith("#") && lines[i - 1]?.startsWith("#EXT-X-STREAM-INF"));
      const absolute = variants.map((v) => new URL(v, url).href);
      const first = absolute[0] ? await peek(absolute[0]) : {};
      return { master: true, variants: absolute, live: Boolean(first.live) };
    }
    const vod = lines.includes("#EXT-X-ENDLIST") || lines.some((l) => /^#EXT-X-PLAYLIST-TYPE:VOD$/i.test(l));
    return { live: !vod };
  } catch {
    return {};
  } finally {
    clearTimeout(timer);
  }
}

function videoLabel(url) {
  try {
    const parts = new URL(url).pathname.split("/").filter(Boolean);
    const useful = parts.reverse().find((p) => !/^(index|playlist|master|chunklist|prog_index|manifest|media)(\.m3u8)?$/i.test(p) && !/^[\d_-]+(\.m3u8)?$/.test(p));
    return decodeURIComponent(useful ?? parts.at(-1) ?? "vídeo").replace(/\.m3u8$/i, "");
  } catch {
    return "vídeo";
  }
}

async function showVideos(tab) {
  const { videos = [] } = (await api.runtime.sendMessage({ tipo: "videos", tabId: tab.id })) ?? {};
  if (!videos.length) return;
  const checked = await Promise.all(videos.map(async (v) => ({ ...v, ...(await peek(v.url)) })));
  // Uma qualidade de uma lista master já listada não aparece de novo.
  const covered = new Set(checked.filter((v) => v.master).flatMap((v) => v.variants));
  const shown = checked.filter((v) => !v.invalid && !covered.has(v.url));
  if (!shown.length) return;
  const list = $("#videos-lista");
  list.replaceChildren(...shown.map((v) => videoItem(v, tab)));
  $("#videos").hidden = false;
}

function videoItem(video, tab) {
  const item = document.createElement("li");
  item.className = "video";
  const name = document.createElement("span");
  name.className = "video-nome";
  name.textContent = tab.title || videoLabel(video.url);
  name.title = video.url.split(/[?#]/)[0];
  const kind = document.createElement("span");
  kind.className = "video-tipo";
  kind.classList.toggle("is-aovivo", Boolean(video.live));
  kind.textContent = video.live ? "● Ao vivo" : video.master ? "Vídeo · várias qualidades" : "Vídeo";
  name.append(kind);
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = video.live ? "Gravar" : "Baixar";
  button.addEventListener("click", async () => {
    button.disabled = true;
    const reply = await api.runtime.sendMessage({ tipo: "baixar-video", url: video.url, tabId: tab.id }).catch((e) => ({ ok: false, erro: String(e) }));
    button.textContent = reply?.ok ? "Enviado" : "Tentar de novo";
    button.disabled = Boolean(reply?.ok);
    if (!reply?.ok) showProblem(reply?.erro ?? "Não consegui enviar ao Rajada.");
  });
  item.append(name, button);
  return item;
}

async function start() {
  try {
    const { ativo = true, ultimo } = await api.storage.local.get(["ativo", "ultimo"]);
    toggle.checked = ativo;
    showLast(ultimo);
  } catch {
    showProblem("Não consegui ler as preferências da extensão.");
  }
  try {
    showConnection(await api.runtime.sendMessage({ tipo: "ping" }));
  } catch {
    showConnection(null);
  }
  try {
    const [tab] = await api.tabs.query({ active: true, currentWindow: true });
    if (tab?.id != null) await showVideos(tab);
  } catch {
    // sem vídeos para mostrar
  }
}

start();
