// Rajada — janela principal: barra de ferramentas, categorias, tabela e barra de status.
// Fala com o motor só por `invoke`; nada de HTML montado a partir de texto externo.
"use strict";

const tauri = window.__TAURI__;
const invoke = tauri.core.invoke;

const POLL_MS = 700;
/** Sem nada baixando, lê a lista com menos frequência. */
const POLL_IDLE_MS = 2000;
const SMOOTHING = 0.45;
const TOAST_MS = 8000;
const MAX_TOASTS = 4;
const MIN_SAMPLE_MS = 300;
const MAX_BACKOFF_MS = 10000;
const CONFIRM_MS = 3000;
const ERROR_EVENT = "rajada://erro";
/** O navegador entregou downloads novos (ponte da extensão). */
const RECEIVED_EVENT = "rajada://recebidos";
/** A pessoa copiou o endereço de um arquivo. */
const COPIED_EVENT = "rajada://copiado";
/** A janelinha "Novo download" desligou a pergunta ("Não perguntar de novo"). */
const SETTINGS_EVENT = "rajada://ajustes";

const STATUS_LABEL = { Queued: "Na fila", Running: "Baixando", Paused: "Pausado", Completed: "Concluído", Failed: "Falhou" };
const CATEGORY_LABEL = { Video: "Vídeo", Music: "Música", Programs: "Programa", Compressed: "Compactado", Documents: "Documento", Other: "Arquivo" };
const CATEGORY_ICON = { Video: "#i-video", Music: "#i-musica", Programs: "#i-programa", Compressed: "#i-compactado", Documents: "#i-documento", Other: "#i-arquivo" };
const WEEKDAYS = [["Mon", "Seg"], ["Tue", "Ter"], ["Wed", "Qua"], ["Thu", "Qui"], ["Fri", "Sex"], ["Sat", "Sáb"], ["Sun", "Dom"]];

/** Grupos da árvore que não são uma categoria de arquivo. */
const GROUP_TEST = {
  todos: () => true,
  pendentes: (d) => d.status !== "Completed",
  concluidos: (d) => d.status === "Completed",
};

const ACTIONS = {
  pausar: "pause_download",
  retomar: "resume_download",
  remover: "remove_download",
  abrir: "open_download",
  pasta: "show_in_folder",
};

const $ = (sel) => document.querySelector(sel);
const number1 = new Intl.NumberFormat("pt-BR", { maximumFractionDigits: 1 });
const clockFormat = new Intl.DateTimeFormat("pt-BR", { hour: "2-digit", minute: "2-digit" });
const dayFormat = new Intl.DateTimeFormat("pt-BR", { day: "2-digit", month: "2-digit" });

const state = {
  downloads: [],
  speed: new Map(),        // id -> { bytes, time, speed }
  lastStatus: new Map(),   // id -> status da rodada anterior
  unseen: new Set(),       // concluídos/falhos que a pessoa ainda não viu
  arriving: new Set(),
  rows: new Map(),         // id -> <tr>
  rowSignature: new Map(), // id -> última foto desenhada da linha
  group: "todos",
  selected: null,
  loaded: false,
  requestSeq: 0,
  appliedSeq: 0,
  failures: 0,
  pollTimer: null,
};

// ---------- Formatação ----------

function formatBytes(bytes) {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${number1.format(value)} ${units[unit]}`;
}

function formatSpeed(bytesPerSecond) {
  return `${formatBytes(bytesPerSecond)}/s`;
}

function formatRemaining(seconds) {
  if (!Number.isFinite(seconds) || seconds <= 0) return "";
  if (seconds < 60) return `${Math.ceil(seconds)} s`;
  const minutes = Math.ceil(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest ? `${hours} h ${rest} min` : `${hours} h`;
}

/** Duração gravada: "4:05" ou "1:02:09". */
function formatDuration(seconds) {
  const s = Math.max(0, Math.floor(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const pad = (n) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s % 60)}` : `${m}:${pad(s % 60)}`;
}

function formatLastTry(seconds) {
  if (!seconds) return "";
  const date = new Date(seconds * 1000);
  const day = date.toDateString() === new Date().toDateString() ? "hoje" : dayFormat.format(date);
  return `${day}, ${clockFormat.format(date)}`;
}

function statusLabel(status) {
  return STATUS_LABEL[status] ?? status;
}

function announce(message) {
  $("#anuncio").textContent = message;
}

function displayName(d) {
  const fromPath = d.path ? d.path.split(/[\\/]/).pop() : "";
  if (fromPath) return fromPath;
  if (d.file_name) return d.file_name;
  try {
    const last = new URL(d.url).pathname.split("/").filter(Boolean).pop();
    return last ? decodeURIComponent(last) : new URL(d.url).hostname;
  } catch {
    return d.url;
  }
}

function hostOf(url) {
  try {
    return new URL(url).hostname.replace(/^www\./, "");
  } catch {
    return "";
  }
}

function isFinished(status) {
  return status === "Completed" || status === "Failed";
}

function findDownload(id) {
  return state.downloads.find((d) => d.id === id);
}

// ---------- Velocidade (medida entre leituras) ----------

function measureSpeed(list, now) {
  const next = new Map();
  for (const d of list) {
    const prev = state.speed.get(d.id) ?? { bytes: d.downloaded, time: now, speed: 0 };
    if (now - prev.time < MIN_SAMPLE_MS && state.speed.has(d.id)) {
      next.set(d.id, prev);
      continue;
    }
    const seconds = (now - prev.time) / 1000;
    const instant = seconds > 0 ? Math.max(0, d.downloaded - prev.bytes) / seconds : 0;
    const speed = d.status === "Running" ? prev.speed * (1 - SMOOTHING) + instant * SMOOTHING : 0;
    next.set(d.id, { bytes: d.downloaded, time: now, speed });
  }
  state.speed = next;
  return [...next.values()].reduce((sum, s) => sum + s.speed, 0);
}

// ---------- Leitura periódica ----------

/** Lê a lista e aplica só se for a resposta mais nova (ações e o ciclo pedem juntos). */
async function refresh() {
  const seq = ++state.requestSeq;
  const list = await invoke("list_downloads");
  if (seq < state.appliedSeq) return;
  state.appliedSeq = seq;
  update(list);
}

/** Ciclo de leitura. Com a janela escondida (na bandeja) ele para; volta ao reaparecer. */
async function poll() {
  state.pollTimer = null;
  try {
    await refresh();
    state.failures = 0;
  } catch (error) {
    state.failures += 1;
    toast(`Não consegui ler a lista de downloads: ${error}`, true);
  } finally {
    if (!document.hidden) {
      const busy = state.downloads.some((d) => d.status === "Running" || d.status === "Queued");
      const base = busy ? POLL_MS : POLL_IDLE_MS;
      state.pollTimer = setTimeout(poll, Math.min(base * 2 ** state.failures, MAX_BACKOFF_MS));
    }
  }
}

function resumePolling() {
  if (document.hidden || state.pollTimer !== null) return;
  poll();
}

function update(list) {
  const total = measureSpeed(list, performance.now());
  const ids = new Set(list.map((d) => d.id));
  for (const d of list) {
    const before = state.lastStatus.get(d.id);
    const justFinished = isFinished(d.status) && (before ? before !== d.status : state.arriving.has(d.id));
    if (state.loaded && justFinished && !state.unseen.has(d.id)) {
      state.unseen.add(d.id);
      announce(`${displayName(d)}: ${statusLabel(d.status).toLowerCase()}.`);
    }
    if (!isFinished(d.status)) state.unseen.delete(d.id);
  }
  for (const id of state.unseen) if (!ids.has(id)) state.unseen.delete(id);
  for (const id of state.arriving) if (!ids.has(id)) state.arriving.delete(id);
  if (state.selected !== null && !ids.has(state.selected)) state.selected = null;
  state.lastStatus = new Map(list.map((d) => [d.id, d.status]));
  state.downloads = list;
  state.loaded = true;
  renderStatusBar(total);
  renderCounts();
  renderTable();
  renderToolbar();
}

// ---------- Barra de status e contagens ----------

function renderStatusBar(total) {
  const count = (status) => state.downloads.filter((d) => d.status === status).length;
  const paused = count("Paused");
  const parts = [
    [count("Running"), "baixando"],
    [count("Queued"), "na fila"],
    [paused, paused === 1 ? "pausado" : "pausados"],
    [count("Failed"), "com falha"],
  ].filter(([n]) => n > 0);
  $("#vel-total").textContent = total < 1024 ? "Tudo parado" : `Baixando a ${formatSpeed(total)}`;
  $("#resumo").textContent = parts.length
    ? parts.map(([n, label]) => `${n} ${label}`).join(" · ")
    : "Nenhum download em andamento";
  const n = state.downloads.length;
  $("#contagem").textContent = n === 1 ? "1 download na lista" : `${n} downloads na lista`;
  $("#pausar-tudo").disabled = !state.downloads.some((d) => d.status === "Running" || d.status === "Queued");
  $("#iniciar-tudo").disabled = !state.downloads.some((d) => d.status === "Paused" || d.status === "Failed");
}

function inGroup(d, group) {
  return GROUP_TEST[group]?.(d) ?? d.category === group;
}

function renderCounts() {
  for (const button of document.querySelectorAll("#categorias button")) {
    const n = state.downloads.filter((d) => inGroup(d, button.dataset.grupo)).length;
    setText(button, ".n", n > 0 ? String(n) : "");
  }
}

// ---------- Tabela ----------

function visibleDownloads() {
  return state.downloads.filter((d) => inGroup(d, state.group));
}

function renderTable() {
  const body = $("#linhas");
  const visible = visibleDownloads();
  const wanted = new Set(visible.map((d) => d.id));
  for (const [id, row] of state.rows) {
    if (!wanted.has(id)) {
      row.remove();
      state.rows.delete(id);
      state.rowSignature.delete(id);
    }
  }
  visible.forEach((d, index) => {
    const row = state.rows.get(d.id) ?? createRow(d.id);
    fillRow(row, d);
    if (body.children[index] !== row) body.insertBefore(row, body.children[index] ?? null);
  });
  renderEmpty(visible.length);
  syncSelection();
}

function renderEmpty(visibleCount) {
  $("#vazio").hidden = visibleCount > 0;
  if (visibleCount > 0) return;
  const filtered = state.downloads.length > 0;
  $("#vazio-titulo").textContent = filtered ? "Nada nesta categoria" : "Nenhum download ainda";
  $("#vazio-texto").textContent = filtered
    ? "Escolha outra categoria à esquerda para ver os demais downloads."
    : "Cole o endereço de um arquivo no campo lá em cima e clique em Baixar.";
}

function createRow(id) {
  const row = $("#modelo-linha").content.firstElementChild.cloneNode(true);
  row.dataset.id = String(id);
  if (state.arriving.delete(id)) {
    row.classList.add("is-chegando");
    row.addEventListener("animationend", () => row.classList.remove("is-chegando"), { once: true });
  }
  state.rows.set(id, row);
  return row;
}

function fillRow(row, d) {
  // Linha parada e sem mudança desde o último desenho: nada a fazer.
  const unseen = state.unseen.has(d.id);
  const signature = `${d.status}|${d.downloaded}|${d.total}|${d.path}|${d.error}|${d.last_try}|${unseen}|${d.live}|${d.media_secs}`;
  if (d.status !== "Running" && state.rowSignature.get(d.id) === signature) return;
  state.rowSignature.set(d.id, signature);
  const name = displayName(d);
  row.dataset.status = d.status;
  row.querySelector(".ic-tipo use").setAttribute("href", CATEGORY_ICON[d.category] ?? CATEGORY_ICON.Other);
  setText(row, ".nome", name);
  row.querySelector(".nome").title = d.url;
  row.querySelector(".novo").hidden = !unseen;
  fillProgress(row, d, name);
  fillPace(row, d);
  setText(row, ".c-ult", formatLastTry(d.last_try));
  const description = d.status === "Failed"
    ? (d.error ?? "Erro desconhecido.")
    : `${d.live ? "Live" : CATEGORY_LABEL[d.category] ?? "Arquivo"} de ${hostOf(d.url) || "endereço local"}`;
  setText(row, ".c-desc", description);
  row.querySelector(".c-desc").title = description;
}

function fillProgress(row, d, name) {
  const bar = row.querySelector(".barra");
  const recording = d.live && d.status === "Running";
  bar.classList.toggle("is-aovivo", recording);
  if (recording) {
    fillRecording(row, bar, d, name);
    return;
  }
  const known = d.total != null && d.total > 0;
  const percent = d.status === "Completed" ? 100 : known ? Math.min(100, (d.downloaded / d.total) * 100) : 0;
  bar.classList.toggle("is-incerta", !known && d.status === "Running");
  bar.querySelector("span").style.width = `${percent}%`;
  bar.setAttribute("aria-label", `Progresso de ${name}`);
  if (known || d.status === "Completed") bar.setAttribute("aria-valuenow", String(Math.round(percent)));
  else bar.removeAttribute("aria-valuenow");
  const showPercent = known && (d.status === "Running" || d.status === "Paused" || d.status === "Queued");
  setText(row, ".sit-texto", showPercent ? `${statusLabel(d.status)} · ${Math.floor(percent)}%` : statusLabel(d.status));

  let size = "";
  if (d.status === "Completed") size = formatBytes(d.total ?? d.downloaded);
  else if (known) size = formatBytes(d.total);
  else if (d.downloaded > 0) size = formatBytes(d.downloaded);
  setText(row, ".c-tam", size);
  const progressText = known ? `${formatBytes(d.downloaded)} de ${formatBytes(d.total)}` : statusLabel(d.status);
  row.querySelector(".c-tam").title = known && d.status !== "Completed" ? progressText : "";
  bar.setAttribute("aria-valuetext", progressText);
}

/** Live sendo gravada: tempo gravado no lugar da porcentagem, tamanho que cresce. */
function fillRecording(row, bar, d, name) {
  const recorded = formatDuration(d.media_secs);
  bar.removeAttribute("aria-valuenow");
  bar.setAttribute("aria-label", `Gravação de ${name}`);
  bar.setAttribute("aria-valuetext", `${recorded} gravados`);
  setText(row, ".sit-texto", `Ao vivo · ${recorded}`);
  setText(row, ".c-tam", d.downloaded > 0 ? formatBytes(d.downloaded) : "");
  row.querySelector(".c-tam").title = "";
}

function fillPace(row, d) {
  const speed = state.speed.get(d.id)?.speed ?? 0;
  const running = d.status === "Running" && speed >= 1024;
  setText(row, ".c-vel", running ? formatSpeed(speed) : "");
  const remaining = running && d.total > d.downloaded ? formatRemaining((d.total - d.downloaded) / speed) : "";
  setText(row, ".c-resta", remaining);
}

function setText(root, selector, text) {
  const el = root.querySelector(selector);
  if (el.textContent !== text) el.textContent = text;
}

// ---------- Seleção ----------

/** Só a linha escolhida entra no Tab (ou a primeira, se nenhuma estiver escolhida). */
function syncSelection() {
  const first = $("#linhas").firstElementChild;
  for (const [id, row] of state.rows) {
    const on = id === state.selected;
    row.setAttribute("aria-selected", String(on));
    row.tabIndex = on || (state.selected === null && row === first) ? 0 : -1;
  }
}

function select(id, { focus = false } = {}) {
  state.selected = id;
  syncSelection();
  const row = state.rows.get(id);
  if (row) {
    markSeen(id);
    if (focus) row.focus();
    row.scrollIntoView({ block: "nearest" });
  }
  renderToolbar();
}

function markSeen(id) {
  if (!state.unseen.delete(id)) return;
  const row = state.rows.get(id);
  if (row) row.querySelector(".novo").hidden = true;
  state.rowSignature.delete(id);
}

/** Setas, Home e End trocam a linha escolhida. Devolve true se a tecla era de movimento. */
function moveSelection(event) {
  const rows = [...$("#linhas").children];
  const current = rows.findIndex((r) => Number(r.dataset.id) === state.selected);
  const targets = {
    ArrowDown: Math.min(rows.length - 1, current + 1),
    ArrowUp: Math.max(0, current - 1),
    Home: 0,
    End: rows.length - 1,
  };
  if (!(event.key in targets) || rows.length === 0) return false;
  event.preventDefault();
  select(Number(rows[targets[event.key]].dataset.id), { focus: true });
  return true;
}

/** Enter ou clique duplo: abre o que terminou, retoma o que parou. */
function defaultAction() {
  const status = findDownload(state.selected)?.status;
  if (status === "Completed") runAction("abrir");
  else if (status === "Paused" || status === "Failed") runAction("retomar");
}

// ---------- Barra de ferramentas ----------

function toolbarButton(action) {
  return document.querySelector(`.ferr[data-acao="${action}"]`);
}

function renderToolbar() {
  const d = findDownload(state.selected);
  const status = d?.status;
  const enabled = {
    retomar: status === "Paused" || status === "Failed",
    pausar: status === "Running" || status === "Queued",
    remover: Boolean(d),
    abrir: status === "Completed",
    pasta: status === "Completed",
  };
  for (const [action, on] of Object.entries(enabled)) toolbarButton(action).disabled = !on;
  // Live: "pausar" não existe; o botão encerra a gravação e guarda o vídeo.
  const live = Boolean(d?.live && status === "Running");
  const pause = toolbarButton("pausar");
  setText(pause, ".rotulo", live ? "Parar gravação" : "Pausar");
  pause.querySelector("use").setAttribute("href", live ? "#i-tudo-pausar" : "#i-pausar");
  pause.title = live ? "Encerrar a gravação e guardar o vídeo" : "";
  const retry = status === "Failed";
  const resume = toolbarButton("retomar");
  setText(resume, ".rotulo", retry ? "Tentar de novo" : "Retomar");
  resume.querySelector("use").setAttribute("href", retry ? "#i-repetir" : "#i-retomar");
  toolbarButton("remover").title = status === "Running"
    ? "Parar e tirar da lista"
    : "Tirar da lista (o arquivo continua no computador)";
  if (status !== "Running") resetRemoveButton();
}

function resetRemoveButton() {
  const button = toolbarButton("remover");
  if (!button.classList.contains("is-confirmar")) return;
  button.classList.remove("is-confirmar");
  clearTimeout(Number(button.dataset.timer));
  setText(button, ".rotulo", "Remover");
}

/** Remover algo que está baixando pede um segundo clique em até 3 s. */
function needsConfirmation(action) {
  const button = toolbarButton("remover");
  if (action !== "remover" || findDownload(state.selected)?.status !== "Running") return false;
  if (button.classList.contains("is-confirmar")) return false;
  button.classList.add("is-confirmar");
  setText(button, ".rotulo", "Confirmar");
  button.dataset.timer = String(setTimeout(resetRemoveButton, CONFIRM_MS));
  announce("Clique de novo em Confirmar para parar e tirar da lista.");
  return true;
}

async function runAction(action) {
  const id = state.selected;
  if (id === null || !ACTIONS[action] || needsConfirmation(action)) return;
  const rows = [...$("#linhas").children];
  const index = rows.findIndex((r) => Number(r.dataset.id) === id);
  const hadFocus = document.activeElement?.closest?.("#linhas") != null;
  try {
    await invoke(ACTIONS[action], { id });
    if (action === "remover") {
      resetRemoveButton();
      state.unseen.delete(id);
      const neighbor = rows[index + 1] ?? rows[index - 1];
      state.selected = neighbor ? Number(neighbor.dataset.id) : null;
    }
    await refresh();
    resumePolling();
  } catch (error) {
    toast(String(error), true);
  }
  if (hadFocus) (state.rows.get(state.selected) ?? $("#endereco")).focus();
}

async function startOrStopAll(command) {
  try {
    await invoke(command);
    await refresh();
    resumePolling();
  } catch (error) {
    toast(String(error), true);
  }
}

function setGroup(button) {
  state.group = button.dataset.grupo;
  for (const b of document.querySelectorAll("#categorias button")) {
    if (b === button) b.setAttribute("aria-current", "true");
    else b.removeAttribute("aria-current");
  }
  renderTable();
  renderToolbar();
}

// ---------- Novo download ----------

async function addFromInput(event) {
  event.preventDefault();
  const input = $("#endereco");
  const urls = input.value.split(/\s+/).filter(Boolean);
  const errorBox = $("#erro-colar");
  if (urls.length === 0) {
    showFieldError(errorBox, "Cole o endereço do arquivo que você quer baixar.");
    input.focus();
    return;
  }
  const rejected = [];
  const messages = [];
  let lastAdded = null;
  for (const url of urls) {
    try {
      // `null`: abriu a janelinha "Novo download"; o item entra na lista quando a pessoa responder.
      const id = await invoke("new_download", { url });
      if (id !== null) {
        lastAdded = id;
        state.arriving.add(id);
      }
    } catch (error) {
      rejected.push(url);
      messages.push(`${url}: ${error}`);
    }
  }
  input.value = rejected.join(" ");
  showFieldError(errorBox, messages.join("\n"));
  try {
    await refresh();
    if (lastAdded !== null) select(lastAdded);
    resumePolling();
  } catch (error) {
    toast(String(error), true);
  }
}

function showFieldError(box, message) {
  box.textContent = message;
  box.hidden = !message;
}

// ---------- Avisos ----------

function toast(message, isError = false) {
  const holder = $("#avisos");
  const repeated = [...holder.children].find((el) => el.dataset.mensagem === message);
  if (repeated) return;
  while (holder.children.length >= MAX_TOASTS) holder.firstElementChild.remove();
  const box = document.createElement("div");
  box.dataset.mensagem = message;
  box.className = isError ? "aviso is-erro" : "aviso";
  const text = document.createElement("p");
  text.textContent = message;
  const close = document.createElement("button");
  close.type = "button";
  close.className = "btn-icone";
  close.setAttribute("aria-label", "Fechar aviso");
  close.innerHTML = '<svg class="ic"><use href="#i-fechar"/></svg>';
  close.addEventListener("click", () => box.remove());
  box.append(text, close);
  holder.append(box);
  if (!isError) setTimeout(() => box.remove(), TOAST_MS);
}

// ---------- Configurações ----------

let settingsOpener = null;
let currentSettings = null;

function buildWeekdayButtons() {
  const holder = $("#dias");
  for (const [code, label] of WEEKDAYS) {
    const button = document.createElement("button");
    button.type = "button";
    button.dataset.dia = code;
    button.textContent = label;
    button.setAttribute("aria-pressed", "false");
    button.addEventListener("click", () =>
      button.setAttribute("aria-pressed", String(button.getAttribute("aria-pressed") !== "true")));
    holder.append(button);
  }
}

function fillSettingsForm(s) {
  const form = $("#form-ajustes");
  $("#pasta-atual").textContent = s.download_dir;
  form.max_concurrent.value = s.max_concurrent;
  form.connections_per_download.value = s.connections_per_download;
  form.speed_limit_kbps.value = s.speed_limit_kbps;
  form.sort_by_category.checked = s.sort_by_category;
  form.notify_on_finish.checked = s.notify_on_finish;
  form.watch_clipboard.checked = s.watch_clipboard;
  form.ask_where_to_save.checked = s.ask_where_to_save;
  form.video_quality.value = String(s.video_quality);
  form.convert_to_mp4.checked = s.convert_to_mp4;
  form.shutdown_when_done.checked = s.schedule.shutdown_when_done;
  fillTime("#usar-inicio", "#hora-inicio", s.schedule.start_at);
  fillTime("#usar-parada", "#hora-parada", s.schedule.stop_at);
  for (const b of document.querySelectorAll("#dias button")) {
    b.setAttribute("aria-pressed", String(s.schedule.weekdays.includes(b.dataset.dia)));
  }
}

function fillTime(checkSel, timeSel, value) {
  $(checkSel).checked = value != null;
  $(timeSel).value = value ? value.slice(0, 5) : "";
  $(timeSel).disabled = value == null;
}

function readTime(checkSel, timeSel) {
  const value = $(timeSel).value;
  return $(checkSel).checked && value ? `${value}:00` : null;
}

function readSettingsForm() {
  const form = $("#form-ajustes");
  return {
    ...currentSettings,
    max_concurrent: Number(form.max_concurrent.value),
    connections_per_download: Number(form.connections_per_download.value),
    speed_limit_kbps: Math.max(0, Math.floor(Number(form.speed_limit_kbps.value) || 0)),
    sort_by_category: form.sort_by_category.checked,
    notify_on_finish: form.notify_on_finish.checked,
    watch_clipboard: form.watch_clipboard.checked,
    ask_where_to_save: form.ask_where_to_save.checked,
    video_quality: Number(form.video_quality.value),
    convert_to_mp4: form.convert_to_mp4.checked,
    schedule: {
      start_at: readTime("#usar-inicio", "#hora-inicio"),
      stop_at: readTime("#usar-parada", "#hora-parada"),
      weekdays: [...document.querySelectorAll('#dias button[aria-pressed="true"]')].map((b) => b.dataset.dia),
      shutdown_when_done: form.shutdown_when_done.checked,
    },
  };
}

function setBackgroundInert(inert) {
  for (const sel of [".ferramentas", ".endereco-barra", "#copiado", ".corpo", ".status", "#avisos"]) $(sel).inert = inert;
}

/** Abre o painel; pelo botão Agendador, já vai direto para os horários. */
/** Diz se a conversão para MP4 vai funcionar neste computador. */
async function showFfmpegHint() {
  const hint = $("#ffmpeg-dica");
  try {
    hint.textContent = (await invoke("ffmpeg_available"))
      ? "FFmpeg encontrado: os vídeos terminam em .mp4."
      : "FFmpeg não encontrado: os vídeos ficam em .ts (abrem no VLC e no player do Windows).";
  } catch {
    hint.textContent = "Usa o FFmpeg, se ele estiver instalado.";
  }
}

async function openSettings(opener, section = null) {
  settingsOpener = opener;
  try {
    currentSettings = await invoke("get_settings");
  } catch (error) {
    toast(`Não consegui ler as configurações: ${error}`, true);
    return;
  }
  fillSettingsForm(currentSettings);
  showFfmpegHint();
  showFieldError($("#erro-ajustes"), "");
  setBackgroundInert(true);
  $("#veu").hidden = false;
  $("#ajustes").hidden = false;
  opener.setAttribute("aria-expanded", "true");
  if (section) {
    section.scrollIntoView({ block: "start" });
    section.querySelector("input").focus({ preventScroll: true });
  } else {
    $("#ajustes .ajustes-corpo").scrollTop = 0;
    $("#form-ajustes").max_concurrent.focus();
  }
}

function closeSettings() {
  setBackgroundInert(false);
  $("#veu").hidden = true;
  $("#ajustes").hidden = true;
  for (const b of document.querySelectorAll('.ferr[aria-controls="ajustes"]')) b.setAttribute("aria-expanded", "false");
  settingsOpener?.focus?.();
}

const NUMBER_FIELDS = [
  ["max_concurrent", 1, 16, "Downloads ao mesmo tempo"],
  ["connections_per_download", 1, 32, "Conexões por download"],
  ["speed_limit_kbps", 0, Number.MAX_SAFE_INTEGER, "Limite de velocidade"],
];

/** Confere os números antes de enviar; devolve a mensagem do primeiro problema. */
function invalidNumberField(form) {
  for (const [name, min, max, label] of NUMBER_FIELDS) {
    const raw = form[name].value.trim();
    const value = Number(raw);
    if (raw === "" || !Number.isInteger(value) || value < min || value > max) {
      form[name].focus();
      return max === Number.MAX_SAFE_INTEGER
        ? `${label}: use um número inteiro (0 deixa sem limite).`
        : `${label}: use um número inteiro de ${min} a ${max}.`;
    }
  }
  return "";
}

async function saveSettings(event) {
  event.preventDefault();
  const form = $("#form-ajustes");
  const problem = invalidNumberField(form);
  showFieldError($("#erro-ajustes"), problem);
  if (problem) return;
  const submit = form.querySelector('button[type="submit"]');
  submit.disabled = true;
  try {
    currentSettings = await invoke("save_settings", { settings: readSettingsForm() });
    closeSettings();
    toast("Configurações salvas.");
  } catch (error) {
    showFieldError($("#erro-ajustes"), String(error));
  } finally {
    submit.disabled = false;
  }
}

async function chooseFolder() {
  try {
    const folder = await invoke("choose_folder");
    if (!folder) return;
    currentSettings = { ...currentSettings, download_dir: folder };
    $("#pasta-atual").textContent = folder;
  } catch (error) {
    showFieldError($("#erro-ajustes"), String(error));
  }
}

/** Mantém o Tab dentro do painel enquanto ele está aberto. */
function trapFocus(event) {
  if (event.key !== "Tab" || $("#ajustes").hidden) return;
  const focusable = [...$("#ajustes").querySelectorAll("button, input, select")].filter((el) => !el.disabled);
  const first = focusable[0];
  const last = focusable[focusable.length - 1];
  if (event.shiftKey && document.activeElement === first) {
    event.preventDefault();
    last.focus();
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault();
    first.focus();
  }
}

// ---------- Endereço copiado ----------

/** Endereço copiado aguardando a resposta da pessoa. */
let copiedUrl = null;

function offerCopied(copied) {
  if (!copied?.url) return;
  copiedUrl = copied.url;
  setText(document, "#copiado-nome", copied.nome || copied.url);
  $("#copiado-nome").title = copied.url;
  $("#copiado").hidden = false;
}

function hideCopied() {
  copiedUrl = null;
  $("#copiado").hidden = true;
}

/** A faixa só some depois que o download entrou na lista; se falhar, ela fica para tentar de novo. */
async function downloadCopied(button) {
  const url = copiedUrl;
  if (!url) return;
  button.disabled = true;
  try {
    const id = await invoke("new_download", { url });
    if (copiedUrl === url) hideCopied();
    if (id === null) return;
    state.arriving.add(id);
    await refresh();
    select(id);
    resumePolling();
  } catch (error) {
    toast(String(error), true);
  } finally {
    button.disabled = false;
  }
}

// ---------- Início ----------

function rowFromEvent(event) {
  const row = event.target.closest(".linha");
  return row ? Number(row.dataset.id) : null;
}

function wireTableEvents() {
  const body = $("#linhas");
  body.addEventListener("click", (e) => {
    const id = rowFromEvent(e);
    if (id !== null) select(id);
  });
  body.addEventListener("dblclick", (e) => {
    const id = rowFromEvent(e);
    if (id === null) return;
    select(id);
    defaultAction();
  });
  body.addEventListener("focusin", (e) => {
    const id = rowFromEvent(e);
    if (id !== null && id !== state.selected) select(id);
  });
  body.addEventListener("keydown", (e) => {
    if (moveSelection(e)) return;
    if (e.key === "Enter") {
      e.preventDefault();
      defaultAction();
    } else if (e.key === "Delete") {
      e.preventDefault();
      runAction("remover");
    }
  });
}

function wireToolbarEvents() {
  for (const button of document.querySelectorAll(".ferr[data-acao]")) {
    button.addEventListener("click", () => runAction(button.dataset.acao));
  }
  $("#iniciar-tudo").addEventListener("click", () => startOrStopAll("start_all"));
  $("#pausar-tudo").addEventListener("click", () => startOrStopAll("stop_all"));
  $("#abrir-ajustes").addEventListener("click", (e) => openSettings(e.currentTarget));
  $("#abrir-agendador").addEventListener("click", (e) => openSettings(e.currentTarget, $("#agendador")));
  $("#categorias").addEventListener("click", (e) => {
    const button = e.target.closest("button[data-grupo]");
    if (button) setGroup(button);
  });
}

function wireSettingsEvents() {
  $("#fechar-ajustes").addEventListener("click", closeSettings);
  $("#cancelar-ajustes").addEventListener("click", closeSettings);
  $("#veu").addEventListener("click", closeSettings);
  $("#form-ajustes").addEventListener("submit", saveSettings);
  $("#escolher-pasta").addEventListener("click", chooseFolder);
  for (const [check, time] of [["#usar-inicio", "#hora-inicio"], ["#usar-parada", "#hora-parada"]]) {
    $(check).addEventListener("change", () => {
      $(time).disabled = !$(check).checked;
      if ($(check).checked) $(time).focus();
    });
  }
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !$("#ajustes").hidden) closeSettings();
    trapFocus(e);
  });
}

function wireEvents() {
  $("#form-colar").addEventListener("submit", addFromInput);
  $("#copiado-ignorar").addEventListener("click", hideCopied);
  $("#copiado-baixar").addEventListener("click", (e) => downloadCopied(e.currentTarget));
  wireToolbarEvents();
  wireTableEvents();
  wireSettingsEvents();
  document.addEventListener("visibilitychange", resumePolling);
}

/** Liga um aviso do motor; se não der, a pessoa fica sabendo. */
function listen(event, handler) {
  tauri.event.listen(event, handler).catch((error) => toast(`Não consegui ligar os avisos do Rajada: ${error}`, true));
}

// ---------- Créditos e "Sobre o Rajada" ----------

function openLink(which) {
  invoke("open_link", { qual: which }).catch((error) => toast(String(error), true));
}

async function openAbout() {
  const version = $("#sobre-versao");
  if (version.textContent === "—") {
    version.textContent = await invoke("app_version").catch(() => "—");
  }
  $("#sobre").showModal();
}

function wireCredits() {
  for (const button of document.querySelectorAll("[data-link]")) {
    button.addEventListener("click", () => openLink(button.dataset.link));
  }
  $("#abrir-sobre").addEventListener("click", openAbout);
  $("#fechar-sobre").addEventListener("click", () => $("#sobre").close());
  // Clique fora do quadro (no fundo escurecido) também fecha.
  $("#sobre").addEventListener("click", (e) => {
    if (e.target === e.currentTarget) e.currentTarget.close();
  });
}

async function start() {
  buildWeekdayButtons();
  wireEvents();
  wireCredits();
  listen(ERROR_EVENT, (event) => toast(String(event.payload), true));
  listen(RECEIVED_EVENT, () => refresh().then(resumePolling).catch((error) => toast(String(error), true)));
  listen(COPIED_EVENT, (event) => offerCopied(event.payload));
  listen(SETTINGS_EVENT, () => {
    // Com o painel aberto, o "Salvar" não pode religar a pergunta sem querer.
    if (currentSettings) currentSettings = { ...currentSettings, ask_where_to_save: false };
    $("#form-ajustes").ask_where_to_save.checked = false;
  });
  try {
    for (const warning of await invoke("take_warnings")) toast(warning, true);
  } catch (error) {
    toast(String(error), true);
  }
  poll();
  $("#endereco").focus();
}

start();
