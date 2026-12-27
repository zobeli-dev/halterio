/* halterio.com/delete-account: which Cloud machines go or stay, a fresh sign-in, one last
   question, and then how far it is. Every call goes to this site's own /api
   (delete-account.ts on the server); this script never sees a token. */
(() => {
  const $ = (sel) => document.querySelector(sel);
  const $$ = (sel) => [...document.querySelectorAll(sel)];

  /** What was chosen, while the person signs in again. Only machine ids. */
  const CHOICES = "halterio_delete_choices";
  const choices = {
    read: () => {
      try {
        const value = JSON.parse(sessionStorage.getItem(CHOICES) ?? "{}");
        return value && typeof value === "object" ? value : {};
      } catch {
        return {};
      }
    },
    write: (value) => {
      try {
        sessionStorage.setItem(CHOICES, JSON.stringify(value));
      } catch {}
    },
    clear: () => {
      try {
        sessionStorage.removeItem(CHOICES);
      } catch {}
    },
  };

  /** The deletion this browser asked for, until it has heard how that went. It can begin for a
   * quarter of an hour, and the answer may have been lost. */
  const ASKED = "halterio_delete_asked";
  const ASKED_MS = 20 * 60_000;
  const asked = {
    write: (id) => {
      try {
        localStorage.setItem(ASKED, JSON.stringify({ id, at: Date.now() }));
      } catch {}
    },
    /** When `id` was asked for here. */
    at: (id) => {
      try {
        const value = JSON.parse(localStorage.getItem(ASKED) ?? "{}");
        return value.id === id ? value.at : undefined;
      } catch {
        return undefined;
      }
    },
    clear: () => {
      try {
        localStorage.removeItem(ASKED);
      } catch {}
    },
  };

  const params = new URLSearchParams(location.search);
  const error = params.get("error");
  // A reload shouldn't repeat a notice.
  if (location.search) history.replaceState(null, "", `/delete-account${location.hash}`);

  const notice = (text, kind = "info") => {
    const el = $("[data-notice]");
    el.textContent = text || "";
    el.dataset.kind = kind;
    el.hidden = !text;
  };
  const ERRORS = {
    expired: "That sign-in took too long or was opened in another browser. Nothing was deleted. Try again.",
    denied: "Sign-in was canceled. Nothing was deleted.",
    signin: "Sign-in didn’t work. Nothing was deleted. Try again in a minute.",
    unavailable: "Sign-in isn’t open on the website yet.",
  };

  const show = (view) => {
    for (const el of $$("[data-view]")) el.hidden = el.dataset.view !== view;
  };

  /** What /api/delete-account said last. `confirmation`: the sign-in made for this, whose number
   * is the deletion's too. */
  let user;
  let machines = [];
  let confirmation;

  // ---------- the machines ----------

  const KINDS = { computer: "Cloud computer", sandbox: "Cloud sandbox", session: "Cloud chat" };
  const el = (tag, props = {}, ...children) => {
    const node = Object.assign(document.createElement(tag), props);
    node.append(...children);
    return node;
  };
  /** Where `m` is and what it is called there: names here may be the same. */
  const where = (m) => [m.workspace ? `${m.provider}, workspace ${m.workspace}` : m.provider, ...(m.providerId ? [", ", el("code", { textContent: m.providerId })] : [])];
  /** What happens to `m`, once it has been said. One on Halterio's own account always goes. */
  const choiceFor = (m, chosen = choices.read()) => (m.keepable ? chosen[m.id] : "delete");
  const undecided = () => machines.filter((m) => choiceFor(m) !== "keep" && choiceFor(m) !== "delete");

  const renderMachines = () => {
    const chosen = choices.read();
    $("[data-machines]").hidden = machines.length === 0;
    $("[data-all]").hidden = machines.filter((m) => m.keepable).length < 4;
    $("[data-machine-list]").replaceChildren(
      ...machines.map((m, i) => {
        const about = el("p", { className: "muted" }, `${KINDS[m.kind] ?? "Machine"} at `, ...where(m), `, ${m.running ? "running now" : "stopped"}`);
        const box = el("fieldset", { className: "machine" }, el("legend", { textContent: m.name }), about);
        if (!m.keepable) {
          box.append(el("p", { className: "muted", textContent: "It runs on Halterio’s own account, so it’s deleted with yours." }));
          return box;
        }
        const option = (value, title, text) =>
          el(
            "label",
            {},
            el("input", { type: "radio", name: `machine-${i}`, value, required: true, checked: chosen[m.id] === value, onchange: () => choices.write({ ...choices.read(), [m.id]: value }) }),
            el("b", { textContent: title }),
            el("span", { textContent: text }),
          );
        box.append(
          el(
            "div",
            { className: "machine-choice" },
            option("delete", "Delete it", "Work on it that isn’t pushed is lost."),
            option("keep", "Keep it", `It stays in your ${m.provider} account as it is${m.running ? ", running" : ""}, and you go on paying for it there. Halterio can’t reach it or stop it any more.`),
          ),
        );
        return box;
      }),
    );
  };

  for (const button of $$("[data-all-to]")) {
    button.addEventListener("click", () => {
      choices.write(Object.fromEntries(machines.filter((m) => m.keepable).map((m) => [m.id, button.dataset.allTo])));
      renderMachines();
    });
  }

  const listed = () => ({
    keep: machines.filter((m) => choiceFor(m) === "keep").map((m) => m.id),
    delete: machines.filter((m) => choiceFor(m) === "delete").map((m) => m.id),
  });

  const renderSummary = () => {
    const box = $("[data-summary]");
    box.hidden = machines.length === 0;
    box.replaceChildren(
      ...[["delete", "Deleted with it"], ["keep", "Kept, and still billed by the provider"]].flatMap(([what, label]) => {
        const these = machines.filter((m) => choiceFor(m) === what);
        if (these.length === 0) return [];
        return [el("p", { className: "muted", textContent: `${label}:` }), el("ul", { className: "left-list" }, ...these.map((m) => el("li", {}, el("b", { textContent: m.name }), " at ", ...where(m))))];
      }),
    );
    $("[data-change]").hidden = !machines.some((m) => m.keepable);
  };

  /** The next question: about the machines, or the last one. */
  const ask = (choosing = false) => {
    renderMachines();
    if (choosing || !confirmation || undecided().length > 0) {
      $("[data-again]").hidden = confirmation !== undefined;
      show("choose");
      return;
    }
    renderSummary();
    show("confirm");
  };

  $("[data-view=choose]").addEventListener("submit", (e) => {
    e.preventDefault();
    notice("");
    if (undecided().length > 0) return;
    if (confirmation) return ask();
    location.assign("/auth/sign-in?for=delete");
  });
  $("[data-change]").addEventListener("click", () => ask(true));

  // ---------- doing it ----------

  $("[data-delete]").addEventListener("click", async () => {
    const button = $("[data-delete]");
    const label = button.textContent;
    button.disabled = true;
    button.textContent = "Starting…";
    notice("");
    const id = confirmation;
    asked.write(id);
    let res;
    let data = {};
    try {
      res = await fetch("/api/delete-account", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ user: user.id, confirmation: id, ...listed() }),
        credentials: "same-origin",
      });
      data = await res.json();
    } catch {
      // Nobody knows now. It has a number, so that can be found out.
    } finally {
      button.disabled = false;
      button.textContent = label;
    }
    if (res?.ok && data.id) {
      choices.clear();
      asked.write(data.id);
      return track(data.id, "running");
    }
    if (!data.error || data.error === "unsure") return track(id, "unsure");
    // Anything else is a clear no.
    asked.clear();
    if (data.error === "busy" || data.error === "under_way") {
      $("[data-why]").textContent = data.message;
      return show("wait");
    }
    if (data.error === "stale") await load();
    else if (data.error === "machines") {
      machines = data.machines;
      ask(true);
    } else if (data.error === "sign_in_again") {
      confirmation = undefined;
      ask();
    } else if (res.status === 401) show("signed-out");
    notice(data.message || `Something went wrong (${res.status}). Nothing was deleted.`, "error");
  });

  // ---------- how far it is ----------

  /** Follow `id` at its own address, which works after a reload too. */
  const track = (id, view) => {
    history.replaceState(null, "", `/delete-account#${id}`);
    return follow(id, view);
  };
  /** It isn't under way: back to the beginning. */
  const over = async (text) => {
    asked.clear();
    history.replaceState(null, "", "/delete-account");
    await load();
    notice(text, "error");
  };

  let following = 0;
  const follow = async (id, view = "loading") => {
    const mine = ++following;
    for (const link of $$("[data-status-link]")) link.href = `/delete-account#${id}`;
    for (const at of $$("[data-id]")) at.textContent = id;
    show(view);
    for (let wait = 5_000; mine === following; wait = Math.min(wait * 1.5, 60_000)) {
      try {
        const res = await fetch(`/api/delete-account/${id}`, { cache: "no-store" });
        if (mine !== following) return;
        if (res.status === 404) {
          const at = asked.at(id);
          if (at === undefined) return over("That link isn’t known. It works for 30 days after the deletion.");
          if (Date.now() - at > ASKED_MS) return over("It didn’t start, so nothing was deleted. You can try again.");
          if (view !== "running") show("unsure");
        }
        const data = await res.json();
        if (mine !== following) return;
        if (data.state === "running") show("running");
        if (data.state === "done") {
          asked.clear();
          const left = Array.isArray(data.left) ? data.left : [];
          $("[data-left]").hidden = left.length === 0;
          // `unsure`: nobody heard whether it was made. Its id is then the name it would have.
          const at = (m) => (m.unsure ? ` at ${m.provider}, which didn’t say whether it was made. Look for ` : ` at ${m.provider}, `);
          $("[data-left-list]").replaceChildren(...left.map((m) => el("li", {}, el("b", { textContent: m.name }), at(m), el("code", { textContent: m.id }))));
          return show("done");
        }
        if (data.state === "failed") return show("failed");
        if (data.state === "not_begun") return over("It couldn’t be started, so nothing was deleted. You can try again.");
      } catch {
        // Asked again after the wait.
      }
      await new Promise((resolve) => setTimeout(resolve, wait));
    }
  };

  const load = async () => {
    following++;
    show("loading");
    let data;
    try {
      const res = await fetch("/api/delete-account", { credentials: "same-origin", cache: "no-store" });
      data = await res.json();
      if (res.status === 503 && data.error === "unavailable") return show("closed");
      if (!res.ok) throw new Error();
    } catch {
      return show("error");
    }
    if (!data.signedIn) {
      if (data.expired) notice("Your sign-in has ended. If you just deleted your account, the link you got shows how far that is.");
      return show("signed-out");
    }
    if (!data.open) return show("closed");
    ({ user, machines, confirmation } = data);
    for (const at of $$("[data-email]")) at.textContent = user.email;
    ask();
  };

  for (const button of $$("[data-retry]")) button.addEventListener("click", () => (notice(""), load()));
  const hashId = () => location.hash.match(/^#([0-9a-f-]{36})$/)?.[1];
  const start = () => (hashId() ? follow(hashId()) : load());
  // Another deletion's link. Any other hash is a place on this page.
  addEventListener("hashchange", () => hashId() && follow(hashId()));
  // Those places are shown without giving up this deletion's address.
  for (const link of $$("[data-place]")) {
    link.addEventListener("click", (e) => {
      e.preventDefault();
      $(link.getAttribute("href")).scrollIntoView();
    });
  }
  // Back to this page with the browser's button: it may come from the cache, so ask again.
  addEventListener("pageshow", (e) => {
    if (e.persisted) start();
  });

  if (error) notice(ERRORS[error] ?? ERRORS.signin, "error");
  start();
})();
