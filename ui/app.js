"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const appWindow = window.__TAURI__.window.getCurrentWindow();

const $ = (id) => document.getElementById(id);
const LANGS = { fr: "Français", en: "English", de: "Deutsch" };

let state = null;
let busy = false;
let draftLang = "fr";

/* ---------- formats ---------- */
const nf1 = new Intl.NumberFormat("fr-FR", { minimumFractionDigits: 1, maximumFractionDigits: 1 });
function gb(b) { return nf1.format(b / 1e9) + " Go"; }
function rate(bps) {
  if (!bps) return "";
  return bps >= 1e6 ? nf1.format(bps / 1e6) + " Mo/s" : Math.round(bps / 1e3) + " ko/s";
}
function eta(sec) {
  if (!isFinite(sec) || sec <= 0) return "";
  sec = Math.round(sec);
  const h = Math.floor(sec / 3600), m = Math.floor((sec % 3600) / 60), s = sec % 60;
  if (h) return `${h} h ${String(m).padStart(2, "0")} restantes`;
  if (m) return `${m} min ${String(s).padStart(2, "0")} s restantes`;
  return `${s} s restantes`;
}

/* ---------- notifications ---------- */
function toast(text, kind = "info", ms = 6000) {
  const el = document.createElement("div");
  el.className = "toast " + kind;
  el.textContent = text;
  $("toasts").appendChild(el);
  const close = () => { el.classList.add("out"); setTimeout(() => el.remove(), 260); };
  el.addEventListener("click", close);
  setTimeout(close, ms);
}

/* ---------- affichage ---------- */
function setStatus(text, dot) {
  $("status-text").textContent = text;
  $("status-dot").className = "status-dot " + (dot || "");
}

function setBar(fraction, mode) {
  const bar = $("bar");
  bar.className = "bar " + (mode || "");
  $("bar-fill").style.width = Math.max(0, Math.min(1, fraction)) * 100 + "%";
}

function setStats(a = "", r = "", e = "") {
  $("stat-amount").textContent = a;
  $("stat-rate").textContent = r;
  $("stat-eta").textContent = e;
}

function setMain(label, enabled, holo) {
  $("btn-main-label").textContent = label;
  $("btn-main").disabled = !enabled;
  $("btn-main").classList.toggle("holo", !!holo);
}

function render() {
  if (!state) return;
  const c = state.config;
  $("build").textContent = state.build;
  $("card-server").textContent = c.server;
  $("card-realm").textContent = c.realm_data_center_id;
  $("card-lang").textContent = LANGS[c.lang] || c.lang;
  $("card-path").textContent = c.install_dir;
  $("card-path").title = c.install_dir;

  const cs = $("card-status");
  const labels = {
    installed: ["Installé", "v-ok"],
    extract_pending: ["Téléchargé, à extraire", "v-warn"],
    download_paused: ["Téléchargement en pause", "v-warn"],
    not_installed: ["Non installé", "v-bad"],
  };
  const [txt, cls] = labels[state.status];
  cs.textContent = busy ? "Installation en cours" : txt;
  cs.className = "card-value " + (busy ? "v-warn" : cls);

  $("btn-cancel").hidden = !busy;
  if (busy) { setMain("En cours", false, true); return; }

  const freeNote = state.free_bytes != null && state.needed_bytes > state.free_bytes
    ? ` Il faut ${gb(state.needed_bytes)} libres, le disque en a ${gb(state.free_bytes)}.` : "";
  switch (state.status) {
    case "installed":
      setMain("Jouer", true, false);
      setStatus(`Prêt. Le jeu se connectera à ${c.server}.`, "ok");
      setBar(1, "");
      setStats("", "", "");
      break;
    case "extract_pending":
      setMain("Extraire", true, true);
      setStatus("Le client est téléchargé : il reste à l'extraire." + freeNote, freeNote ? "bad" : "warn");
      setBar(1, "");
      setStats(gb(state.zip_total) + " téléchargés");
      break;
    case "download_paused":
      setMain("Reprendre", true, true);
      setStatus("Téléchargement en pause : il reprendra là où il s'est arrêté." + freeNote, freeNote ? "bad" : "warn");
      setBar(state.part_bytes / state.zip_total, "");
      setStats(`${gb(state.part_bytes)} / ${gb(state.zip_total)}`);
      break;
    default:
      setMain("Installer", true, true);
      setStatus(`Le client WildStar ${state.build} (${gb(state.zip_total)}) sera téléchargé puis extrait.` + freeNote, freeNote ? "bad" : "");
      setBar(0, "");
      setStats(state.free_bytes != null ? `Espace libre : ${gb(state.free_bytes)} (il en faut ${gb(state.needed_bytes)})` : "");
  }
}

async function refresh() {
  state = await invoke("get_state");
  busy = state.busy;
  render();
  fillDrawer();
}

/* ---------- progression ---------- */
listen("progress", ({ payload: p }) => {
  busy = true;
  const frac = p.total ? p.done / p.total : 0;
  setStatus(p.message, "busy");
  if (p.phase === "repair") {
    setBar(1, "indeterminate");
    setStats("", "", "");
    return;
  }
  setBar(frac, p.phase === "extract" ? "active extract" : "active");
  setStats(`${gb(p.done)} / ${gb(p.total)}`, rate(p.rate), p.rate ? eta((p.total - p.done) / p.rate) : "");
});

listen("install-finished", async ({ payload }) => {
  busy = false;
  await refresh();
  if (payload.ok) toast(payload.message, "ok");
  else if (payload.message === "Annulé.") toast("Installation mise en pause. Elle reprendra où elle s'est arrêtée.", "warn");
  else { toast(payload.message, "bad", 12000); setStatus(payload.message, "bad"); }
});

/* ---------- actions ---------- */
$("btn-main").addEventListener("click", async () => {
  if (!state || busy) return;
  try {
    if (state.status === "installed") {
      setMain("Lancement…", false, false);
      setStatus("Vérification des fichiers de Patch…", "busy");
      const res = await invoke("play");
      for (const n of res.notes) toast(n, "warn", 9000);
      setStatus("WildStar est lancé. Bon jeu sur Nexus !", "ok");
      setTimeout(render, 4000);
      $("btn-main").disabled = false;
      setMain("Jouer", true, false);
    } else {
      busy = true;
      render();
      setStatus("Préparation…", "busy");
      setBar(0, "indeterminate");
      await invoke("install");
    }
  } catch (e) {
    busy = false;
    await refresh();
    toast(String(e), "bad", 12000);
    setStatus(String(e), "bad");
  }
});

$("btn-cancel").addEventListener("click", () => {
  setStatus("Arrêt en cours…", "busy");
  invoke("cancel_install");
});

/* ---------- fenêtre ---------- */
$("btn-min").addEventListener("click", () => appWindow.minimize());
$("btn-close").addEventListener("click", () => {
  if (busy && !confirm("Une installation est en cours. Fermer le launcher la met en pause ; elle reprendra au prochain lancement. Fermer ?")) return;
  appWindow.close();
});
document.querySelector(".titlebar").addEventListener("dblclick", (e) => {
  if (!e.target.closest("button")) appWindow.toggleMaximize();
});

/* ---------- réglages ---------- */
function openDrawer(open) {
  $("drawer").classList.toggle("open", open);
  $("drawer").setAttribute("aria-hidden", String(!open));
  $("scrim").hidden = !open;
  if (open) fillDrawer();
}
$("btn-settings").addEventListener("click", () => openDrawer(!$("drawer").classList.contains("open")));
$("btn-drawer-close").addEventListener("click", () => openDrawer(false));
$("scrim").addEventListener("click", () => openDrawer(false));
document.addEventListener("keydown", (e) => { if (e.key === "Escape") openDrawer(false); });

function draftConfig() {
  return {
    ...state.config,
    install_dir: $("f-dir").value.trim(),
    server: $("f-server").value.trim(),
    lang: draftLang,
    realm_data_center_id: Math.max(0, parseInt($("f-realm").value, 10) || 0),
    connections: Math.min(16, Math.max(1, parseInt($("f-conn").value, 10) || 8)),
    field_kit: $("f-fieldkit").checked,
    delete_zip: $("f-delete").checked,
    close_on_launch: $("f-close").checked,
  };
}

function updateCmdline() {
  const c = draftConfig();
  const s = c.server || "bezgelor.com";
  $("f-cmdline").textContent =
    `WildStar64.exe /auth ${s} /authNc ${s} /lang ${c.lang} /patcher ${s} /SettingsKey WildStar /realmDataCenterId ${c.realm_data_center_id}`;
}

function fillDrawer() {
  if (!state || $("drawer").classList.contains("dirty")) return;
  const c = state.config;
  $("f-dir").value = c.install_dir;
  $("f-server").value = c.server;
  $("f-realm").value = c.realm_data_center_id;
  $("f-conn").value = c.connections;
  $("f-delete").checked = c.delete_zip;
  $("f-fieldkit").checked = c.field_kit;
  $("f-fieldkit-state").textContent = state.field_kit_installed ? "Installé." : "Non installé.";
  $("f-close").checked = c.close_on_launch;
  draftLang = c.lang;
  document.querySelectorAll("#f-lang button").forEach((b) => b.classList.toggle("on", b.dataset.lang === draftLang));
  $("f-dir").disabled = $("btn-browse").disabled = busy;
  updateCmdline();
}

$("drawer").addEventListener("input", () => { $("drawer").classList.add("dirty"); updateCmdline(); });
document.querySelectorAll("#f-lang button").forEach((b) => b.addEventListener("click", (e) => {
  e.preventDefault();
  draftLang = b.dataset.lang;
  document.querySelectorAll("#f-lang button").forEach((x) => x.classList.toggle("on", x === b));
  $("drawer").classList.add("dirty");
  updateCmdline();
}));

$("btn-browse").addEventListener("click", async (e) => {
  e.preventDefault();
  const dir = await invoke("choose_folder");
  if (dir) { $("f-dir").value = dir; $("drawer").classList.add("dirty"); updateCmdline(); }
});

$("btn-open-dir").addEventListener("click", () => invoke("open_install_dir").catch((e) => toast(String(e), "bad")));

$("btn-save").addEventListener("click", async () => {
  try {
    const fieldKitChanged = draftConfig().field_kit !== state.config.field_kit;
    state = await invoke("save_config", { config: draftConfig() });
    $("drawer").classList.remove("dirty");
    render();
    fillDrawer();
    openDrawer(false);
    toast("Réglages enregistrés.", "ok", 2500);
    if (fieldKitChanged) {
      try {
        const msg = await invoke("sync_field_kit");
        if (msg) toast(msg, "ok", 4000);
      } catch (e) {
        toast(String(e), "bad", 8000);
      }
      state = await invoke("get_state");
      fillDrawer();
    }
  } catch (e) {
    toast(String(e), "bad", 8000);
  }
});

/* ---------- ciel étoilé ---------- */
(function starfield() {
  const cv = $("stars"), ctx = cv.getContext("2d");
  let stars = [], w = 0, h = 0;
  const reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;
  function resize() {
    const dpr = window.devicePixelRatio || 1;
    w = cv.clientWidth; h = cv.clientHeight;
    cv.width = w * dpr; cv.height = h * dpr;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    stars = Array.from({ length: Math.round((w * h) / 2600) }, () => ({
      x: Math.random() * w, y: Math.random() * h,
      r: Math.random() * 1.4 + 0.2, s: Math.random() * 0.25 + 0.03,
      t: Math.random() * Math.PI * 2, c: Math.random() < 0.12 ? "255,210,140" : Math.random() < 0.3 ? "150,230,255" : "255,255,255",
    }));
  }
  function frame(now) {
    ctx.clearRect(0, 0, w, h);
    for (const s of stars) {
      if (!reduce) { s.x -= s.s; if (s.x < -2) { s.x = w + 2; s.y = Math.random() * h; } }
      const a = 0.45 + 0.55 * Math.sin(now / 900 + s.t);
      ctx.fillStyle = `rgba(${s.c},${a.toFixed(2)})`;
      ctx.beginPath(); ctx.arc(s.x, s.y, s.r, 0, Math.PI * 2); ctx.fill();
    }
    if (!reduce) requestAnimationFrame(frame);
  }
  addEventListener("resize", resize);
  resize();
  requestAnimationFrame(frame);
})();

/* ---------- mise à jour du launcher ---------- */
let updateInfo = null;

async function checkUpdate(manual) {
  try {
    updateInfo = await invoke("check_update");
    $("f-version").textContent = updateInfo.current;
    if (updateInfo.available) {
      $("update-text").textContent = `Launcher ${updateInfo.latest} disponible (vous avez ${updateInfo.current})`;
      $("btn-update").textContent = updateInfo.automatic ? "Mettre à jour" : "Télécharger";
      $("update-bar").hidden = false;
    } else if (manual) {
      toast(`Le launcher est à jour (${updateInfo.current}).`, "ok", 3000);
    }
  } catch (e) {
    if (manual) toast("Recherche de mise à jour impossible : " + e, "bad", 8000);
  }
}

listen("update-progress", ({ payload: p }) => {
  $("update-progress").hidden = false;
  $("update-fill").style.width = (p.total ? (p.done / p.total) * 100 : 0) + "%";
  $("update-text").textContent = `Téléchargement de la version ${updateInfo ? updateInfo.latest : ""}… ${gb(p.done).replace(" Go", "")} / ${gb(p.total)}`;
});

$("btn-update").addEventListener("click", async () => {
  if (busy) { toast("Attendez la fin de l'installation du client avant de mettre le launcher à jour.", "warn"); return; }
  $("btn-update").disabled = true;
  try {
    await invoke("apply_update");
    // Sans mise à jour automatique, la page de la Release s'est ouverte et le launcher reste ouvert.
    $("update-bar").hidden = true;
  } catch (e) {
    toast(String(e), "bad", 12000);
    $("update-progress").hidden = true;
  } finally {
    $("btn-update").disabled = false;
  }
});
$("btn-update-later").addEventListener("click", () => { $("update-bar").hidden = true; });
$("btn-check-update").addEventListener("click", () => checkUpdate(true));

refresh().catch((e) => toast(String(e), "bad", 12000));
checkUpdate(false);
