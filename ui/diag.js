"use strict";
/* Panneau « Vérifier et réparer ». Utilise $, invoke, toast et openDrawer de app.js, openAddons de addons.js. */

let diagText = "";
let diagRunning = false;

function openDiag(open) {
  if (open) { openDrawer(false); openAddons(false); }
  $("diag").classList.toggle("open", open);
  $("diag").setAttribute("aria-hidden", String(!open));
  $("scrim").hidden = !open;
  if (open) runDiag();
}
$("btn-diag").addEventListener("click", (e) => { e.preventDefault(); openDiag(true); });
$("btn-diag-close").addEventListener("click", () => openDiag(false));
$("btn-diag-run").addEventListener("click", () => runDiag());
$("scrim").addEventListener("click", () => openDiag(false));
document.addEventListener("keydown", (e) => { if (e.key === "Escape") openDiag(false); });
["btn-settings", "btn-addons"].forEach((id) => $(id).addEventListener("click", () => {
  $("diag").classList.remove("open");
  $("diag").setAttribute("aria-hidden", "true");
}));

$("btn-diag-copy").addEventListener("click", async () => {
  try {
    // Copie par Windows ; hors Windows, par la page.
    await invoke("copy_text", { text: diagText }).catch(() => navigator.clipboard.writeText(diagText));
    toast("Rapport copié : collez-le sur Discord.", "ok");
  } catch (e) {
    toast("Copie impossible : " + e, "bad");
  }
});

const DIAG_ICON = { ok: "✓", info: "i", warn: "!", fail: "✕" };

async function runDiag() {
  if (diagRunning) return;
  diagRunning = true;
  $("btn-diag-run").disabled = $("btn-diag-copy").disabled = true;
  $("diag-summary").className = "diag-summary";
  $("diag-summary").textContent = "Vérification en cours…";
  $("diag-list").replaceChildren();
  try {
    const r = await invoke("run_diagnosis");
    diagText = r.text;
    const fails = r.checks.filter((c) => c.level === "fail").length;
    const warns = r.checks.filter((c) => c.level === "warn").length;
    $("diag-summary").className = "diag-summary " + (fails ? "fail" : warns ? "warn" : "ok");
    $("diag-summary").textContent = fails
      ? `${fails} problème${fails > 1 ? "s" : ""} à régler (en rouge).`
      : warns
        ? `Rien de bloquant, ${warns} point${warns > 1 ? "s" : ""} à surveiller.`
        : "Tout est bon.";
    for (const c of r.checks) {
      const row = document.createElement("div");
      row.className = "diag-row " + c.level;
      const icon = document.createElement("span");
      icon.className = "diag-icon";
      icon.textContent = DIAG_ICON[c.level] || "?";
      const body = document.createElement("div");
      const title = document.createElement("b");
      title.textContent = c.title;
      const detail = document.createElement("span");
      detail.textContent = " " + c.detail;
      body.append(title, detail);
      if (c.todo) {
        const todo = document.createElement("small");
        todo.textContent = c.todo;
        body.append(todo);
      }
      row.append(icon, body);
      $("diag-list").append(row);
    }
    $("btn-diag-copy").disabled = false;
  } catch (e) {
    $("diag-summary").className = "diag-summary fail";
    $("diag-summary").textContent = String(e);
  } finally {
    diagRunning = false;
    $("btn-diag-run").disabled = false;
  }
}
