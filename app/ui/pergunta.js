// Rajada — janelinha "Novo download": mostra o arquivo e pergunta onde salvar.
// O pedido (com os cookies do navegador) fica no app; aqui só chega o número dele.
"use strict";

const invoke = window.__TAURI__.core.invoke;

const CATEGORIES = [
  ["Compressed", "Compactados", "#i-compactado"],
  ["Documents", "Documentos", "#i-documento"],
  ["Music", "Músicas", "#i-musica"],
  ["Programs", "Programas", "#i-programa"],
  ["Video", "Vídeos", "#i-video"],
  ["Other", "Outros", "#i-arquivo"],
];
const number1 = new Intl.NumberFormat("pt-BR", { maximumFractionDigits: 1 });

const $ = (sel) => document.querySelector(sel);
const id = Number(new URLSearchParams(location.search).get("id"));

const page = {
  folders: {},
  name: "",
  /** A pessoa mexeu no caminho: trocar o tipo não o reescreve mais. */
  pathEdited: false,
  busy: false,
};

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

function joinPath(folder, name) {
  const sep = folder.includes("\\") ? "\\" : "/";
  return folder.endsWith(sep) ? folder + name : folder + sep + name;
}

function baseName(path) {
  return path.split(/[\\/]/).pop() || path;
}

function showError(message) {
  const box = $("#erro");
  box.textContent = message;
  box.hidden = !message;
  $("#caminho").setAttribute("aria-invalid", String(Boolean(message)));
}

function setIcon(category) {
  const found = CATEGORIES.find(([key]) => key === category) ?? CATEGORIES[CATEGORIES.length - 1];
  $("#icone-tipo").setAttribute("href", found[2]);
}

function rebuildPath() {
  if (page.pathEdited) return;
  const folder = page.folders[$("#tipo").value] ?? "";
  $("#caminho").value = folder ? joinPath(folder, page.name) : page.name;
}

function showName(name) {
  const topo = $("#nome-topo");
  topo.textContent = name;
  topo.title = name;
}

async function load() {
  const info = await invoke("pending_info", { id });
  page.folders = Object.fromEntries(info.pastas.map((p) => [p.categoria, p.pasta]));
  page.name = info.nome;
  const select = $("#tipo");
  for (const [key, label] of CATEGORIES) select.add(new Option(label, key));
  select.value = info.categoria;
  setIcon(info.categoria);
  const address = $("#endereco");
  address.textContent = info.url;
  address.title = info.url;
  showName(info.nome);
  rebuildPath();
  $("#comecar").focus();
  probe();
}

/** Tamanho (e, se o navegador não deu, o nome) vêm do site; a janela já funciona sem eles. */
async function probe() {
  const size = $("#tamanho");
  try {
    const found = await invoke("probe_pending", { id });
    if (found.nome && !page.pathEdited) {
      page.name = found.nome;
      showName(found.nome);
      rebuildPath();
    }
    size.classList.toggle("is-incerto", found.tamanho == null);
    size.textContent = found.tamanho == null ? "O site não informou" : formatBytes(found.tamanho);
  } catch (error) {
    size.classList.add("is-incerto");
    size.textContent = String(error);
  }
}

function setBusy(busy) {
  page.busy = busy;
  for (const button of document.querySelectorAll("button")) button.disabled = busy;
}

async function answer(later) {
  if (page.busy) return;
  const path = $("#caminho").value.trim();
  if (!path) {
    showError("Escolha onde salvar o arquivo.");
    $("#caminho").focus();
    return;
  }
  showError("");
  setBusy(true);
  try {
    await invoke("answer_pending", {
      id,
      resposta: { caminho: path, categoria: $("#tipo").value, depois: later, nao_perguntar: $("#nao-perguntar").checked },
    });
    // O app fecha esta janela.
  } catch (error) {
    showError(String(error));
    setBusy(false);
    $("#caminho").focus();
  }
}

function cancel() {
  invoke("cancel_pending", { id }).catch(() => window.close());
}

async function browse() {
  if (page.busy) return;
  try {
    const picked = await invoke("choose_save_path", { caminho: $("#caminho").value });
    if (!picked) return;
    page.pathEdited = true;
    $("#caminho").value = picked;
    showName(baseName(picked));
    showError("");
  } catch (error) {
    showError(String(error));
  }
}

function wire() {
  $("#form-pergunta").addEventListener("submit", (e) => {
    e.preventDefault();
    answer(false);
  });
  $("#depois").addEventListener("click", () => answer(true));
  $("#cancelar").addEventListener("click", cancel);
  $("#procurar").addEventListener("click", browse);
  $("#tipo").addEventListener("change", () => {
    setIcon($("#tipo").value);
    rebuildPath();
  });
  $("#caminho").addEventListener("input", () => {
    page.pathEdited = true;
    showName(baseName($("#caminho").value.trim()));
    showError("");
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !page.busy) cancel();
  });
}

wire();
load().catch((error) => {
  showName("Pedido indisponível");
  showError(String(error));
  for (const sel of ["#comecar", "#depois", "#procurar"]) $(sel).disabled = true;
});
