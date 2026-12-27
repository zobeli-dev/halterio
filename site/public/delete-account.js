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

  /** What /api/delete-account said last. */
  let machines = [];
  let confirmed = false;

  // ---------- the machines ----------

  const KINDS = { computer: "Cloud computer", sandbox: "Cloud sandbox", session: "Cloud chat" };
  const el = (tag, props = {}, ...children) => {
    const node = Object.assign(document.createElement(tag), props);
    node.append(...children);
    return node;
  };
  /** What happens to `m`, once it has been said. One on Halterio's own account always goes. */
  const choiceFor = (m, chosen = choices.read()) => (m.keepable ? chosen[m.id] : "delete");
  const undecided = () => machines.filter((m) => choiceFor(m) !== "keep" && choiceFor(m) !== "delete");

  const renderMachines = () => {
    const chosen = choices.read();
    $("[data-machines]").hidden = machines.length === 0;
    $("[data-all]").hidden = machines.filter((m) => m.keepable).length < 4;
    $("[data-machine-list]").replaceChildren(
      ...machines.map((m, i) => {
        const about = el("p", { className: "muted", textContent: `${KINDS[m.kind] ?? "Machine"} at ${m.provider}, ${m.running ? "running now" : "stopped"}` });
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
    const names = (what) => machines.filter((m) => choiceFor(m) === what).map((m) => `${m.name} (${m.provider})`).join(", ");
    const lines = [["Deleted with it", names("delete")], ["Kept, and still billed by the provider", names("keep")]].filter(([, text]) => text);
    const box = $("[data-summary]");
    box.hidden = lines.length === 0;
    box.replaceChildren(el("ul", { className: "facts" }, ...lines.map(([label, text]) => el("li", {}, el("b", { textContent: `${label}: ` }), text))));
    $("[data-change]").hidden = !machines.some((m) => m.keepable);
  };

  /** The next question: about the machines, or the last one. */
  const ask = (choosing = false) => {
    renderMachines();
    if (choosing || !confirmed || undecided().length > 0) {
      $("[data-again]").hidden = confirmed;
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
    if (confirmed) return ask();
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
    try {
      const res = await fetch("/api/delete-account", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(listed()),
        credentials: "same-origin",
      });
      const data = await res.json().catch(() => ({}));
      if (res.ok) {
        choices.clear();
        history.replaceState(null, "", `/delete-account#${data.id}`);
        return follow(data.id);
      }
      notice(data.message || `Something went wrong (${res.status}). Nothing was deleted.`, "error");
      if (data.error === "machines") {
        machines = data.machines;
        return ask(true);
      }
      if (data.error === "sign_in_again") {
        confirmed = false;
        return ask();
      }
      if (res.status === 401) return show("signed-out");
    } catch {
      notice("Halterio’s servers didn’t answer, so we can’t tell whether it started. Reload this page: if you’re signed out, it did.", "error");
    } finally {
      button.disabled = false;
      button.textContent = label;
    }
  });

  // ---------- how far it is ----------

  let following = 0;
  const follow = async (id) => {
    const mine = ++following;
    $("[data-status-link]").href = `/delete-account#${id}`;
    $("[data-id]").textContent = id;
    show("running");
    for (let wait = 5_000; mine === following; wait = Math.min(wait * 1.5, 60_000)) {
      try {
        const res = await fetch(`/api/delete-account/${id}`, { cache: "no-store" });
        if (mine !== following) return;
        if (res.status === 404) {
          notice("That link isn’t known. It works for 30 days after the deletion.", "error");
          return load();
        }
        const data = await res.json();
        if (data.state === "done") {
          const left = Array.isArray(data.left) ? data.left : [];
          $("[data-left]").hidden = left.length === 0;
          // `unsure`: nobody heard whether it was made. Its id is then the name it would have.
          const where = (m) => (m.unsure ? ` at ${m.provider}, which didn’t say whether it was made. Look for ` : ` at ${m.provider} `);
          $("[data-left-list]").replaceChildren(...left.map((m) => el("li", {}, el("b", { textContent: m.name }), where(m), el("code", { textContent: m.id }))));
          return show("done");
        }
        if (data.state === "failed") return show("failed");
        if (data.state === "not_begun") {
          notice("It couldn’t be started, so nothing was deleted. Try again.", "error");
          return load();
        }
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
      if (data.expired) notice("Your sign-in ended. If you had just deleted your account, that is under way.");
      return show("signed-out");
    }
    if (!data.open) return show("closed");
    machines = data.machines;
    confirmed = data.confirmed;
    for (const at of $$("[data-email]")) at.textContent = data.user.email;
    ask();
  };

  $("[data-retry]").addEventListener("click", load);
  const start = () => {
    const id = location.hash.slice(1);
    return /^[0-9a-f-]{36}$/.test(id) ? follow(id) : load();
  };
  addEventListener("hashchange", start);
  // Back to this page with the browser's button: it may come from the cache, so ask again.
  addEventListener("pageshow", (e) => {
    if (e.persisted) start();
  });

  if (error) notice(ERRORS[error] ?? ERRORS.signin, "error");
  start();
})();
