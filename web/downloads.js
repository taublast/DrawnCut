// The newest release's installers, from the public downloads repo. Each button downloads its system's
// installer directly; until a release has that file, the button stays off (no link to a page of files).
const REPO = "taublast/DrawnCut.Releases";
const mac = /Mac|iPhone|iPad/.test(navigator.platform) || /Mac OS/.test(navigator.userAgent);
const off = b => { b.removeAttribute("href"); b.setAttribute("aria-disabled", "true"); b.classList.add("soon"); };
document.querySelectorAll("[data-os]").forEach(b => {
  off(b);
  if ((b.dataset.os === "mac") === mac) b.classList.add("main");
});
// Put the visitor's own system first.
document.querySelectorAll(".btns").forEach(row => { const m = row.querySelector(".main"); if (m) row.prepend(m); });
fetch(`https://api.github.com/repos/${REPO}/releases`).then(r => r.ok ? r.json() : []).then(list => {
  const rel = list.find(r => !r.draft && !r.prerelease);
  const note = document.querySelectorAll("[data-version]");
  if (!rel) { note.forEach(n => n.textContent = n.dataset.soon); return; }
  const asset = end => rel.assets.find(a => a.name.endsWith(end));
  document.querySelectorAll("[data-os]").forEach(b => {
    const a = asset(b.dataset.os === "mac" ? "-macos.dmg" : "-windows-x64-setup.exe");
    if (a) { b.href = a.browser_download_url; b.removeAttribute("aria-disabled"); b.classList.remove("soon"); }
  });
  note.forEach(n => n.textContent = n.dataset.ver.replace("{v}", rel.tag_name.replace(/^v/, "")));
  const notes = document.getElementById("notes");
  if (notes) notes.textContent = rel.body || "";
}).catch(() => {});
// The language menu closes on a click elsewhere and on Esc.
const shut = e => document.querySelectorAll("details.lang-menu[open]").forEach(d => { if (!e || !d.contains(e.target)) d.open = false; });
document.addEventListener("pointerdown", shut);
document.addEventListener("keydown", e => { if (e.key === "Escape") shut(); });
