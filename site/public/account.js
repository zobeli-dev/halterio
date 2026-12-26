/* halterio.com/account: sign in with the Halterio account and pick its workspace. Every call
   goes to this site's own /api (account.ts on the server), which holds the tokens; this
   script never sees one. */
(() => {
  const $ = (sel) => document.querySelector(sel);
  const $$ = (sel) => [...document.querySelectorAll(sel)];

  const error = new URLSearchParams(location.search).get("error");
  // A reload shouldn't repeat a notice.
  if (location.search) history.replaceState(null, "", "/account");

  const notice = (text, kind = "info") => {
    const el = $("[data-notice]");
    el.textContent = text || "";
    el.dataset.kind = kind;
    el.hidden = !text;
  };

  const ERRORS = {
    expired: "That sign-in took too long or was opened in another browser. Try again.",
    denied: "Sign-in was canceled.",
    signin: "Sign-in didn’t work. Try again in a minute.",
    unavailable: "Sign-in isn’t open on the website yet.",
  };
  if (error) notice(ERRORS[error] ?? ERRORS.signin, "error");

  const show = (view) => {
    for (const el of $$("[data-view]")) el.hidden = el.dataset.view !== view;
  };

  const post = async (path, body) => {
    const res = await fetch(path, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body ?? {}),
      credentials: "same-origin",
    });
    const data = await res.json().catch(() => ({}));
    if (res.status === 401) {
      load();
      throw new Error(data.message || "Sign in again.");
    }
    if (!res.ok) throw new Error(data.message || `Something went wrong (${res.status}).`);
    return data;
  };

  const restore = (button) => {
    if (button.dataset.label === undefined) return;
    button.textContent = button.dataset.label;
    button.removeAttribute("data-label");
    button.disabled = false;
  };

  /** Run `work` with `button` busy; show what went wrong. */
  const busy = async (button, label, work) => {
    button.dataset.label ??= button.textContent;
    button.disabled = true;
    button.textContent = label;
    try {
      await work();
    } catch (err) {
      notice(err.message, "error");
      restore(button);
    }
  };

  // ---------- views ----------

  const renderWorkspaces = (orgs) => {
    const list = $("[data-ws-list]");
    list.replaceChildren();
    for (const org of orgs) {
      const li = document.createElement("li");
      const button = document.createElement("button");
      button.type = "button";
      button.className = "ws-pick";
      button.textContent = org.name;
      button.addEventListener("click", () => busy(button, "Opening…", async () => {
        await post("/api/workspace", { organizationId: org.id });
        await load();
      }));
      li.append(button);
      list.append(li);
    }
    list.hidden = orgs.length === 0;
    $("[data-ws-new] label").textContent = orgs.length ? "Or start a new workspace" : "Name your workspace";
  };

  const load = async () => {
    let data;
    try {
      const res = await fetch("/api/account", { credentials: "same-origin", cache: "no-store" });
      data = await res.json();
      if (!res.ok) throw new Error(data.message || `The server answered ${res.status}.`);
    } catch (err) {
      show("signed-out");
      notice(`Your account couldn’t be loaded: ${err.message}`, "error");
      return;
    }
    if (!data.signedIn) {
      if (data.signInAvailable === false) return show("unavailable");
      if (data.expired) notice("Your session ended. Sign in again.");
      return show("signed-out");
    }
    if (!data.org) {
      renderWorkspaces(data.orgs ?? []);
      return show("workspace");
    }
    $("[data-email]").textContent = data.user.email;
    $("[data-avatar]").textContent = (data.user.email || "?").slice(0, 1);
    $("[data-workspace]").textContent = data.org.name;
    show("account");
  };

  $("[data-ws-new]").addEventListener("submit", (e) => {
    e.preventDefault();
    const name = e.target.elements.name.value.trim();
    if (!name) return;
    busy(e.target.querySelector("button"), "Creating…", async () => {
      await post("/api/workspace", { name });
      await load();
    });
  });

  // Back to this page with the browser's button: it may come from the cache, so ask again.
  addEventListener("pageshow", (e) => {
    if (e.persisted) load();
  });

  load();
})();
