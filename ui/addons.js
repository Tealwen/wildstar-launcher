"use strict";
/* Onglet Add-ons : add-ons installés et catalogue CurseForge. Utilise $, invoke et toast de app.js. */

const nfInt = new Intl.NumberFormat("fr-FR");
let installed = [];          // add-ons sur le disque (commande addons_list)
let updatable = new Map();   // dossier → id CurseForge, pour les add-ons qui ont une nouvelle version
let cfQuery = "";
let cfNext = 0;
let cfLoaded = false;
let working = false;

/* ---------- panneau ---------- */
function openAddons(open) {
  if (open) openDrawer(false);
  $("addons").classList.toggle("open", open);
  $("addons").setAttribute("aria-hidden", String(!open));
  $("scrim").hidden = !open;
  if (open) refreshInstalled();
}
$("btn-addons").addEventListener("click", () => openAddons(!$("addons").classList.contains("open")));
$("btn-addons-close").addEventListener("click", () => openAddons(false));
$("scrim").addEventListener("click", () => openAddons(false));
$("btn-settings").addEventListener("click", () => {
  $("addons").classList.remove("open");
  $("addons").setAttribute("aria-hidden", "true");
});
document.addEventListener("keydown", (e) => { if (e.key === "Escape") openAddons(false); });

function showTab(name) {
  document.querySelectorAll(".tab").forEach((t) => t.classList.toggle("on", t.dataset.tab === name));
  $("tab-installed").hidden = name !== "installed";
  $("tab-catalog").hidden = name !== "catalog";
  if (name === "catalog" && !cfLoaded) search("");
  if (name === "catalog") $("cf-q").focus();
}
document.querySelectorAll(".tab").forEach((t) => t.addEventListener("click", () => showTab(t.dataset.tab)));

/* Bloque les boutons pendant une opération, pour ne pas en lancer deux à la fois. */
async function run(fn) {
  if (working) return;
  working = true;
  document.querySelectorAll("#addons button").forEach((b) => { if (!b.dataset.keep) b.disabled = true; });
  try {
    await fn();
  } catch (e) {
    toast(String(e), "bad", 9000);
  } finally {
    working = false;
    document.querySelectorAll("#addons button").forEach((b) => { if (!b.dataset.keep) b.disabled = false; });
  }
}

/* ---------- éléments ---------- */
function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
}
function logo(url, name) {
  if (url) {
    const img = el("img", "addon-logo");
    img.alt = "";
    img.loading = "lazy";
    img.src = url;
    return img;
  }
  return el("div", "addon-logo", (name || "?").trim().charAt(0).toUpperCase());
}
function button(label, cls, onClick) {
  const b = el("button", cls, label);
  b.addEventListener("click", onClick);
  return b;
}
const TRASH = '<svg viewBox="0 0 24 24"><path d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3"/></svg>';

/* ---------- installés ---------- */
async function refreshInstalled() {
  try {
    const r = await invoke("addons_list");
    installed = r.addons;
    renderInstalled(r.dir);
  } catch (e) {
    toast(String(e), "bad");
  }
}

function renderInstalled(dir) {
  const list = $("installed-list");
  list.replaceChildren();
  $("addons-count").textContent = installed.length ? String(installed.length) : "";
  if (dir === null) {
    list.append(el("div", "addon-empty", "Les add-ons ne sont gérés que sous Windows pour l'instant."));
    return;
  }
  if (!installed.length) {
    list.append(el("div", "addon-empty", "Aucun add-on installé. Cherchez-en un dans l'onglet CurseForge, ou installez un zip."));
    return;
  }
  for (const a of installed) {
    const row = el("div", "addon" + (a.enabled ? "" : " off"));
    row.append(logo(null, a.name));

    const main = el("div", "addon-main");
    const title = el("div", "addon-title");
    title.append(el("b", null, a.name));
    if (a.author) title.append(el("span", null, "par " + a.author));
    if (a.field_kit) title.append(el("span", "badge sun", "Bezgelor"));
    else if (a.origin) title.append(el("span", "badge", "CurseForge"));
    else title.append(el("span", "badge", "Manuel"));
    if (updatable.has(a.folder)) title.append(el("span", "badge new", "Mise à jour"));
    main.append(title);
    const desc = a.description || (a.folder !== a.name ? "Dossier " + a.folder : "");
    const d = el("div", "addon-desc", desc);
    d.title = desc;
    main.append(d);
    row.append(main);

    const actions = el("div", "addon-actions");
    if (updatable.has(a.folder)) {
      actions.append(button("Mettre à jour", "btn-small primary", () => installFromCurseForge(updatable.get(a.folder), a.name)));
    }
    const toggle = el("label", "toggle");
    toggle.title = a.enabled ? "Désactiver" : "Activer";
    const input = el("input");
    input.type = "checkbox";
    input.checked = a.enabled;
    input.addEventListener("change", () => setEnabled(a, input.checked));
    toggle.append(input, el("i"));
    actions.append(toggle);
    if (!a.field_kit) {
      const del = el("button", "icon-btn");
      del.title = "Supprimer";
      del.innerHTML = TRASH;
      del.addEventListener("click", () => removeAddon(a));
      actions.append(del);
    }
    row.append(actions);
    list.append(row);
  }
}

function setEnabled(a, enabled) {
  run(async () => {
    const msg = await invoke("addons_set_enabled", { folder: a.folder, enabled });
    toast(msg || `${a.name} ${enabled ? "activé" : "désactivé"}.`, "ok", 2500);
    if (a.field_kit && state) state.config.field_kit = enabled;
  }).then(refreshInstalled);
}

function removeAddon(a) {
  if (!window.confirm(`Supprimer définitivement l'add-on « ${a.name} » (dossier ${a.folder}) ?\n\nSes réglages sauvegardés par le jeu sont gardés.`)) return;
  run(async () => {
    await invoke("addons_remove", { folder: a.folder });
    updatable.delete(a.folder);
    toast(`${a.name} supprimé.`, "ok", 2500);
  }).then(refreshInstalled);
}

$("btn-addon-zip").addEventListener("click", () => run(async () => {
  const done = await invoke("addons_install_zip");
  if (done) toast(`Installé : ${done.join(", ")}.`, "ok", 4000);
}).then(refreshInstalled));

$("btn-addon-dir").addEventListener("click", () => invoke("addons_open_dir").catch((e) => toast(String(e), "bad")));

$("btn-addon-updates").addEventListener("click", () => run(async () => {
  const ups = await invoke("addons_updates");
  updatable = new Map(ups.map(([folder, id]) => [folder, id]));
  const fromCf = installed.filter((a) => a.origin).length;
  if (!fromCf) toast("Seuls les add-ons installés depuis l'onglet CurseForge peuvent être mis à jour ici.", "info", 6000);
  else if (!ups.length) toast("Tous vos add-ons CurseForge sont à jour.", "ok", 3500);
  else toast(`${ups.length} mise${ups.length > 1 ? "s" : ""} à jour disponible${ups.length > 1 ? "s" : ""}.`, "ok", 4000);
}).then(refreshInstalled));

function installFromCurseForge(id, name) {
  return run(async () => {
    const done = await invoke("addons_install_curseforge", { modId: id });
    for (const f of done) updatable.delete(f);
    toast(`${name} installé${done.length > 1 ? " (" + done.join(", ") + ")" : ""}.`, "ok", 4000);
  }).then(async () => {
    await refreshInstalled();
    if (!$("tab-catalog").hidden) renderCatalogState();
  });
}

/* ---------- catalogue CurseForge ---------- */
$("cf-form").addEventListener("submit", (e) => {
  e.preventDefault();
  search($("cf-q").value.trim());
});
$("cf-more").addEventListener("click", () => search(cfQuery, cfNext));

function search(q, index = 0) {
  return run(async () => {
    if (index === 0) {
      $("cf-list").replaceChildren(el("div", "addon-empty", "Recherche…"));
      $("cf-more").hidden = true;
    }
    let page;
    try {
      page = await invoke("addons_search", { q, index });
    } catch (e) {
      $("cf-list").replaceChildren(el("div", "addon-empty", String(e)));
      cfLoaded = false;
      return;
    }
    cfLoaded = true;
    cfQuery = q;
    cfNext = index + page.mods.length;
    if (index === 0) $("cf-list").replaceChildren();
    if (index === 0 && !page.mods.length) {
      $("cf-list").append(el("div", "addon-empty", q ? `Aucun add-on WildStar pour « ${q} ».` : "Le catalogue est vide."));
    }
    for (const m of page.mods) $("cf-list").append(catalogRow(m));
    $("cf-more").hidden = !page.mods.length || cfNext >= page.total;
    renderCatalogState();
  });
}

function catalogRow(m) {
  const row = el("div", "addon");
  row.dataset.mod = m.id;
  row.append(logo(m.logo, m.name));
  const main = el("div", "addon-main");
  const title = el("div", "addon-title");
  title.append(el("b", null, m.name));
  if (m.authors.length) title.append(el("span", null, "par " + m.authors.join(", ")));
  title.append(el("span", null, nfInt.format(m.downloads) + " téléchargements"));
  main.append(title);
  const d = el("div", "addon-desc", m.summary);
  d.title = m.summary;
  main.append(d);
  row.append(main);
  const actions = el("div", "addon-actions");
  if (m.url) actions.append(button("Page", "btn-ghost", () => invoke("open_link", { url: m.url }).catch((e) => toast(String(e), "bad"))));
  const install = button("Installer", "btn-small primary", () => installFromCurseForge(m.id, m.name));
  install.dataset.install = "1";
  if (m.distribution === false) {
    install.disabled = true;
    install.dataset.keep = "1";
    install.title = "L'auteur n'autorise le téléchargement que sur le site de CurseForge.";
  }
  actions.append(install);
  row.append(actions);
  return row;
}

/* Marque « Installé » les add-ons du catalogue qu'on a déjà. */
function renderCatalogState() {
  const have = new Set(installed.filter((a) => a.origin).map((a) => a.origin.curseforge_id));
  document.querySelectorAll("#cf-list .addon").forEach((row) => {
    const b = row.querySelector("[data-install]");
    if (!b || b.dataset.keep) return;
    const id = Number(row.dataset.mod);
    b.textContent = have.has(id) ? "Réinstaller" : "Installer";
    b.className = have.has(id) ? "btn-small" : "btn-small primary";
  });
}
