/* Halterio's site: the nav's frost, the reader's platform, the platform cards, the accordion and the
   copy button. The page works without this script. (The landing's live window is live.js.) */
(() => {
  document.documentElement.classList.replace("no-js", "js");

  /* ---------- Nav: clear over the hero, frosted once the page scrolls ---------- */
  const header = document.querySelector("[data-header]");
  if (header) {
    const onScroll = () => header.classList.toggle("is-scrolled", scrollY > 24);
    addEventListener("scroll", onScroll, { passive: true });
    onScroll();
  }

  /* The small-screen menu uses the same links, including the account when signed in. */
  const nav = document.querySelector(".bar .nav");
  if (nav) {
    const compact = matchMedia("(max-width: 60rem)");
    const actions = document.querySelector(".nav-cta");
    const links = [...actions.querySelectorAll(".nav-account, .nav-github, .nav-app")];
    const toggle = document.createElement("button");
    toggle.type = "button";
    toggle.className = "menu-toggle";
    nav.id = "primary-nav";
    toggle.setAttribute("aria-controls", nav.id);
    toggle.setAttribute("aria-label", "Navigation menu");
    nav.before(toggle);
    const setMenu = (open) => {
      if (toggle.getAttribute("aria-expanded") !== String(open)) toggle.setAttribute("aria-expanded", String(open));
    };
    const layout = () => {
      setMenu(false);
      if (compact.matches) nav.append(...links);
      else actions.prepend(...links);
    };
    layout();
    compact.addEventListener("change", layout);
    toggle.addEventListener("click", () => setMenu(toggle.getAttribute("aria-expanded") !== "true"));
    document.addEventListener("click", (e) => {
      if (!toggle.contains(e.target)) setMenu(false);
    });
    document.addEventListener("focusin", (e) => {
      if (!nav.contains(e.target) && e.target !== toggle) setMenu(false);
    });
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && toggle.getAttribute("aria-expanded") === "true") {
        setMenu(false);
        toggle.focus();
      }
    });
  }

  /* ---------- Platform cards: shown without JS, folded behind "Windows and Linux" with it ----------
     Only the landing folds them (it has the revealing pill); the download page shows them always. */
  const platforms = document.getElementById("platforms");
  const revealers = [...document.querySelectorAll('[data-reveal="platforms"]')];
  const folds = Boolean(platforms) && revealers.length > 0;
  const setOpen = (open) => {
    if (!folds) return;
    platforms.hidden = !open;
    for (const r of revealers) if (r.hasAttribute("aria-expanded")) r.setAttribute("aria-expanded", String(open));
  };
  const reveal = (scroll) => {
    setOpen(true);
    if (scroll) platforms.scrollIntoView({ behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth", block: "start" });
  };
  if (folds) {
    setOpen(location.hash === "#platforms");
    for (const r of revealers) {
      r.addEventListener("click", (e) => {
        e.preventDefault();
        // The pill toggles; any other link to #platforms (the footer, the Linux button) only opens.
        if (r.hasAttribute("aria-expanded") && !platforms.hidden) return setOpen(false);
        reveal(!r.hasAttribute("aria-expanded"));
        history.replaceState(null, "", "#platforms");
      });
    }
    addEventListener("hashchange", () => { if (location.hash === "#platforms") reveal(true); });
  }

  /* ---------- The reader's platform ----------
     The markup is the macOS version. On Windows and Linux the download pills, the size label and
     the highlighted card switch to that platform; Linux opens the cards, since it installs with a command. */
  const detectOS = () => {
    const uad = navigator.userAgentData?.platform;
    const plat = uad || navigator.platform || "";
    const hint = plat + " " + navigator.userAgent;
    if (/android|iphone|ipad|ipod|cros/i.test(hint)) return null;
    if (/win/i.test(plat) || /windows/i.test(navigator.userAgent)) return "windows";
    if (/mac/i.test(hint)) return "macos";
    if (/linux|x11/i.test(hint)) return "linux";
    return null;
  };
  const GLYPH = { macos: "#g-apple", windows: "#g-windows", linux: "#g-linux" };
  const DL = {
    windows: { href: "/download/windows", label: "Download for Windows", size: "v0.14.0 · 41 MB", others: "macOS and Linux" },
    linux: { href: "/download#linux", label: "Download for Linux", size: "v0.14.0 · x86_64, arm64", others: "All platforms" },
  };
  const os = detectOS();
  // A phone can browse the desktop installers, but shouldn't start a Mac download.
  if (!os) {
    const onDownloads = platforms && !folds;
    for (const link of document.querySelectorAll("[data-dl]")) {
      link.href = onDownloads ? "#platforms" : "/download";
      link.querySelector(".glyph")?.remove();
      if (link.dataset.dl !== "nav") link.querySelector("[data-dl-label]").textContent = onDownloads ? "Choose your platform" : "Get the desktop app";
    }
    for (const el of document.querySelectorAll("[data-dl-size]")) el.hidden = true;
    for (const el of document.querySelectorAll("[data-dl-others]")) el.textContent = "All platforms";
  }
  if (os) {
    document.documentElement.dataset.osDetected = os;
    const d = DL[os];
    if (d) {
      for (const a of document.querySelectorAll("[data-dl]")) {
        a.href = d.href;
        a.querySelector("use")?.setAttribute("href", GLYPH[os]);
        const label = a.querySelector("[data-dl-label]");
        if (label && a.dataset.dl !== "nav") label.textContent = d.label;
        // Linux installs with a command: on the landing, unfold the platform cards; elsewhere, go to the download page.
        if (os === "linux" && folds) {
          a.href = "#platforms";
          a.dataset.reveal = "platforms";
          a.addEventListener("click", (e) => { e.preventDefault(); reveal(true); history.replaceState(null, "", "#platforms"); });
        }
      }
      for (const el of document.querySelectorAll("[data-dl-size]")) el.textContent = d.size;
      for (const el of document.querySelectorAll("[data-dl-others]")) el.textContent = d.others;
    }
    for (const card of document.querySelectorAll(".dl-card")) card.classList.toggle("is-yours", card.dataset.os === os);
  }

  /* ---------- Download page: each file's SHA-256, from the signed release manifest (the server checks the signature) ---------- */
  const sums = document.querySelector("[data-checksums]");
  if (sums) {
    const status = document.querySelector("[data-checksums-status]");
    fetch("/download/checksums", { cache: "no-store" })
      .then((res) => (res.ok ? res.json() : Promise.reject(new Error(String(res.status)))))
      .then((data) => {
        for (const row of sums.querySelectorAll("[data-sum]")) {
          const file = data.files?.[row.dataset.sum];
          if (!file) { row.hidden = true; continue; }
          row.querySelector("[data-sum-name]").textContent = file.name;
          row.querySelector("[data-sum-hash]").textContent = file.sha256;
        }
        sums.hidden = false;
        if (status) status.textContent = `Halterio ${data.version}:`;
      })
      .catch(() => { if (status) status.textContent = "The checksums can’t be loaded right now. Try again in a minute."; });
  }

  /* ---------- Accordion: one open at a time (the name attribute does this natively; this covers older browsers) ---------- */
  const groups = new Map();
  for (const d of document.querySelectorAll("details[name]")) {
    const list = groups.get(d.name) ?? [];
    list.push(d);
    groups.set(d.name, list);
    d.addEventListener("toggle", () => {
      if (d.open) for (const other of groups.get(d.name)) if (other !== d) other.open = false;
    });
  }

  /* ---------- Accordion: equal-height bodies, so the split never jumps ---------- */
  const accordion = document.querySelector(".accordion");
  if (accordion) {
    const bodies = [...accordion.querySelectorAll(".acc-body")];
    const measure = document.createElement("div");
    measure.className = "acc-measure";
    measure.setAttribute("aria-hidden", "true");
    accordion.append(measure);
    const fit = () => {
      measure.replaceChildren(...bodies.map((p) => p.cloneNode(true)));
      const tallest = Math.max(...[...measure.children].map((p) => p.getBoundingClientRect().height));
      measure.replaceChildren();
      accordion.style.setProperty("--acc-body", Math.ceil(tallest) + "px");
    };
    fit();
    document.fonts?.ready.then(fit);
    if ("ResizeObserver" in window) {
      let width = 0;
      new ResizeObserver(([entry]) => {
        const w = Math.round(entry.contentRect.width);
        if (w !== width) { width = w; fit(); }
      }).observe(accordion);
    }
  }

  /* ---------- Copy the install command ---------- */
  for (const btn of document.querySelectorAll("[data-copy]")) {
    const source = document.getElementById(btn.dataset.copy);
    const label = btn.querySelector("[data-copy-label]");
    let timer;
    btn.addEventListener("click", async () => {
      if (!source) return;
      try {
        await navigator.clipboard.writeText(source.textContent.trim());
        if (label) label.textContent = "Copied";
      } catch {
        // No clipboard access: select the command so it can be copied by hand.
        const range = document.createRange();
        range.selectNodeContents(source);
        const sel = getSelection();
        sel?.removeAllRanges();
        sel?.addRange(range);
        if (label) label.textContent = os === "macos" ? "Press ⌘C" : "Press Ctrl+C";
      }
      clearTimeout(timer);
      timer = setTimeout(() => { if (label) label.textContent = "Copy"; }, 2000);
    });
  }

  // The hero paints from its still artwork until the particle renderer is ready.
  const flight = document.querySelector(".flight");
  if (flight && !navigator.connection?.saveData) {
    const reduced = matchMedia("(prefers-reduced-motion: reduce)");
    const start = () => import("/flight.js").then(({ animateFlight }) => animateFlight(flight, reduced)).catch(() => {});
    if (reduced.matches) reduced.addEventListener("change", start, { once: true });
    else start();
  }

  /* ---------- The wings in 3D (flock.js, which brings three.js): only on a page with a place for them,
     never under reduced motion or data saving, and only once the page has painted ---------- */
  if (document.querySelector("[data-flock]") && !matchMedia("(prefers-reduced-motion: reduce)").matches && !navigator.connection?.saveData) {
    const load = () => import("/flock.js").catch(() => {});
    if ("requestIdleCallback" in window) requestIdleCallback(load, { timeout: 3000 });
    else setTimeout(load, 800);
  }

  /* ---------- Signed in (a readable hint cookie, no secret): the nav shows Account beside the web app ---------- */
  if (/(?:^|;\s*)halterio_account=1/.test(document.cookie)) {
    for (const a of document.querySelectorAll(".nav-account[data-account-link]")) a.hidden = false;
  }
})();
