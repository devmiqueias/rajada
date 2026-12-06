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
}

start();
