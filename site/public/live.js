/* Halterio landing: the working wings and the live window.
   The window under the headline is a small copy of the app's inbox running ten sample sessions. Agents
   work, one asks for you, you answer (or, left alone, the demo answers itself), it finishes with a pull
   request and settles. Nothing here talks to a server; the tasks below are the whole of it.
   Without this script the page shows a screenshot instead. */
(() => {
  const reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;

  /* ---------- The wings: the mark as a 5 × 5 dot matrix ----------
     A port of the web app's Wings.tsx (and the desktop's loaders/wings.rs): one <i> per cell, .r0–.r4 its
     row (the tone), .d1/.d2 how many columns it is out from the centre line (how early the fold dims it).
     The beat itself is CSS (styles.css, "The working wings"). */
  const DOTS = ["X...X", "XX.XX", "XXXXX", "XX.XX", ".X.X."];
  const cells = DOTS.map((dots, row) => [...dots].map((dot, col) => (dot === "X" ? `<i class="r${row} d${Math.abs(col - 2)}"></i>` : '<i class="o"></i>')).join("")).join("");
  /* The fold interpolates a registered custom property; without it the wings only breathe. */
  const canFold = typeof CSS !== "undefined" && typeof CSS.registerProperty === "function";
  /* Put the element's beat on the document's clock, so every pair of wings on the page folds together and
     wings that start later join the beat instead of starting open (the desktop's shared pulse clock). */
  const joinTheBeat = (el) => {
    if (typeof el.getAnimations !== "function") return;
    for (const animation of el.getAnimations()) animation.startTime = 0;
  };
  const fillWings = (root) => {
    for (const el of root.querySelectorAll(".wings:empty")) {
      el.innerHTML = cells;
      if (!canFold) el.classList.add("still");
      joinTheBeat(el);
    }
  };
  fillWings(document);

  const frame = document.querySelector("[data-live]");
  if (!frame) return;

  /* ---------- The cast ---------- */
  const AGENTS = {
    claude: { mark: "mark-claude", name: "Claude Code", model: "Opus 5.5", effort: "High" },
    codex: { mark: "mark-openai", name: "Codex" },
    cursor: { mark: "mark-cursor", name: "Cursor" },
    devin: { mark: "mark-devin", name: "Devin" },
    pi: { mark: "mark-pi", name: "Pi" },
    opencode: { mark: "mark-opencode", name: "opencode" },
    grok: { mark: "mark-grok", name: "Grok" },
  };
  const SLOTS = ["claude", "codex", "claude", "cursor", "devin", "claude", "pi", "opencode", "grok", "codex"];
  const ALLOW = [["Allow"], ["Deny"]];
  /* p project, t title, b branch, ask the person's message, say the agent's summary (trusted HTML), f the file
     in the Changes pane with its +/− counts and lines, run the command on the working line, q what it asks. */
  const TASKS = [
    { p: "fieldnotes", t: "Design the landing page", b: "fieldnotes/landing-page", ask: "Design the landing page. Use the green from the design system.",
      say: "The first version is in <code>landing.html</code>, open in the Design pane. The mobile pass is running in its own worktree.",
      f: "site/landing.html", n: [212, 0], d: [["+", 14, "<h1>Make room for <em>good</em> work.</h1>"], ["+", 15, '<p class="lead">Notes for people who build.</p>'], ["+", 16, '<a class="button" href="/start">Start writing</a>']],
      run: "pnpm build", q: { k: "Question", q: "Which headline should the page lead with?", o: [["Make room for good work", "Short, and in the product’s voice"], ["Notes for people who build", "Says who it’s for"]] } },
    { p: "api-server", t: "Rate limiter for /v2", b: "api/rate-limit", ask: "Add rate limiting to the /v2 ingest endpoint.",
      say: "Every ingest call carries an API key, so the limit can be per key. Two designs fit; they differ in how they treat bursts.",
      f: "src/ingest/limiter.rs", n: [96, 4], d: [[" ", 21, "pub async fn ingest(req: Request) -> Result<Response> {"], ["+", 22, "    let key = req.api_key()?;"], ["+", 23, "    limiter.check(&key).await?;"], [" ", 24, "    let batch = req.json::<Batch>().await?;"]],
      run: "cargo test -p api limiter", q: { k: "Question", q: "Which strategy should the limiter use?", o: [["Token bucket per API key", "Allows short bursts, refills steadily"], ["Sliding window per API key", "Strict: never more than N in any 60 s"]] } },
    { p: "api-server", t: "Retry idempotent webhooks", b: "api/retry-webhooks", ask: "Webhook deliveries give up on the first 502. Retry the idempotent ones.",
      say: "Deliveries now retry up to five times, keyed by the event’s idempotency key. 27 tests pass.",
      f: "src/webhooks/retry.ts", n: [140, 31], d: [[" ", 41, "export async function deliver(event: WebhookEvent) {"], ["-", 42, "  return post(event.url, event.body);"], ["+", 42, "  return retry(() => post(event.url, event.body), {"], ["+", 43, "    attempts: 5, key: event.idempotencyKey,"], ["+", 44, "  });"]],
      run: "pnpm test webhooks", q: { k: "Approve", q: "Run <code>pnpm test webhooks --runInBand</code>?", o: ALLOW } },
    { p: "fieldnotes", t: "Add dark mode toggle", b: "fieldnotes/dark-mode", ask: "Add a dark mode toggle to settings. Follow the system by default.",
      say: "The toggle is in Settings → Appearance and follows the system until you change it.",
      f: "src/settings/Appearance.tsx", n: [58, 6], d: [[" ", 12, "export function Appearance() {"], ["+", 13, '  const [theme, setTheme] = useTheme("system");'], ["-", 14, '  return <Section title="Appearance" />;'], ["+", 14, "  return <ThemePicker value={theme} onChange={setTheme} />;"]],
      run: "pnpm test settings", q: { k: "Approve", q: "Install <code>@fieldnotes/tokens@2.1.0</code> with pnpm?", o: ALLOW } },
    { p: "fieldnotes-ios", t: "Haptics on the approval sheet", b: "ios/approval-haptics", ask: "Add haptics when a request is approved or denied on the sheet.",
      say: "Approve plays a success notification and Deny a light impact. Both respect the system setting.",
      f: "Sources/Approval/ApprovalSheet.swift", n: [24, 2], d: [[" ", 58, 'Button("Approve") {'], ["+", 59, "    haptics.notify(.success)"], [" ", 60, "    model.approve(request)"], [" ", 61, "}"]],
      run: "xcodebuild test -scheme Fieldnotes", q: { k: "Approve", q: "Boot the iPhone 17 simulator to try the sheet?", o: ALLOW } },
    { p: "api-server", t: "Fix the flaky upload test", b: "api/upload-test", ask: "upload_resumes_after_disconnect fails about one run in ten. Find out why and fix it.",
      say: "The test raced on a shared port: the helper closed its listener before the server bound it. It now keeps the listener open.",
      f: "tests/common/mod.rs", n: [18, 9], d: [[" ", 10, "pub fn spawn_server() -> TestServer {"], ["-", 11, "    let port = free_port();"], ["-", 12, '    TestServer::bind(("127.0.0.1", port))'], ["+", 11, '    let listener = TcpListener::bind("127.0.0.1:0")?;'], ["+", 12, "    TestServer::from_listener(listener)"]],
      run: "cargo test -p api upload", q: { k: "Approve", q: "Run the upload suite ten times to be sure?", o: ALLOW } },
    { p: "fieldnotes", t: "Audit contrast on the light theme", b: "fieldnotes/contrast", ask: "Check every text colour on the light theme against WCAG AA.",
      say: "Four tokens were under 4.5:1. I darkened them only as far as AA needs.",
      f: "design/tokens.css", n: [4, 4], d: [["-", 31, "  --muted: #8a8fa8;"], ["+", 31, "  --muted: #5f647e;"], ["-", 32, "  --link: #6f86ff;"], ["+", 32, "  --link: #3d57e0;"]],
      run: "pnpm contrast", q: { k: "Question", q: "Placeholder text is at 3.9:1. Darken it too?", o: [["Darken it to 4.5:1", "Matches the rest of the audit"], ["Leave it", "AA exempts placeholder text"]] } },
    { p: "docs", t: "Rewrite the quickstart for 0.6", b: "docs/quickstart-06", ask: "Rewrite the quickstart for 0.6. The install command changed.",
      say: "The quickstart now opens with the one-line install and ends on the first note.",
      f: "docs/quickstart.md", n: [41, 38], d: [[" ", 3, "## Install"], ["-", 5, "Download the archive and unpack it."], ["+", 5, "curl -fsSL https://fieldnotes.dev/install.sh | sh"], [" ", 7, "## Your first note"]],
      run: "pnpm docs:build", q: { k: "Question", q: "Keep the Homebrew section?", o: [["Keep it", "It still works on 0.6"], ["Move it to Other installs", "Keeps the quickstart to one path"]] } },
    { p: "api-server", t: "Migrate the notes schema", b: "api/notes-schema", ask: "Add the archived_at column to notes and backfill it.",
      say: "The migration is reversible and the backfill runs in batches of 5,000.",
      f: "migrations/0042_notes_archived_at.sql", n: [19, 0], d: [["+", 1, "ALTER TABLE notes ADD COLUMN archived_at timestamptz;"], ["+", 2, "CREATE INDEX notes_archived_at_idx ON notes (archived_at);"]],
      run: "sqlx migrate run", q: { k: "Approve", q: "Run the migration against the staging database?", o: ALLOW } },
    { p: "fieldnotes", t: "Onboarding copy pass", b: "fieldnotes/onboarding-copy", ask: "Tighten the onboarding copy. Sentence case everywhere.",
      say: "Eleven strings changed. Buttons now say what they do.",
      f: "src/onboarding/strings.ts", n: [11, 11], d: [["-", 8, '  cta: "Get Started Now!",'], ["+", 8, '  cta: "Create your first note",']],
      run: "pnpm lint", q: { k: "Question", q: "“Workspace” or “notebook” for the top-level thing?", o: [["Notebook", "What the app already calls it"], ["Workspace", "What the API calls it"]] } },
    /* The pool: a settled slot starts one of these next. */
    { p: "api-server", t: "Paginate the audit log API", b: "api/audit-pagination", ask: "The audit log endpoint returns everything. Add cursor pagination.",
      say: "The endpoint takes a cursor and a limit of up to 200, and returns <code>next_cursor</code>.",
      f: "src/audit/list.rs", n: [73, 12], d: [[" ", 30, "pub async fn list(q: Query<ListParams>) -> Json<Page> {"], ["-", 31, "    let rows = audit::all(&db).await?;"], ["+", 31, "    let rows = audit::page(&db, q.cursor, q.limit.min(200)).await?;"]],
      run: "cargo test -p api audit", q: { k: "Question", q: "What should the default page size be?", o: [["50", "Matches the other list endpoints"], ["100", "Fewer round trips for exports"]] } },
    { p: "fieldnotes", t: "Polish the command palette", b: "fieldnotes/command-palette", ask: "The command palette feels slow to open. Find out why.",
      say: "The palette rebuilt its index on every open. It now builds once and updates on change: 140 ms down to 9.",
      f: "src/palette/index.ts", n: [35, 22], d: [["-", 18, "  const index = buildIndex(commands);"], ["+", 18, "  const index = useMemo(() => buildIndex(commands), [commands]);"]],
      run: "pnpm bench palette", q: { k: "Approve", q: "Run the palette benchmark in Chrome?", o: ALLOW } },
    { p: "fieldnotes-ios", t: "Crash on cold start when offline", b: "ios/cold-start", ask: "The app crashes on a cold start in airplane mode. Fix it.",
      say: "The sync client force-unwrapped the session. It now starts offline and syncs when the network returns.",
      f: "Sources/Sync/SyncClient.swift", n: [16, 5], d: [["-", 44, "let session = store.session!"], ["+", 44, "guard let session = store.session else { return .offline }"]],
      run: "xcodebuild test -scheme Fieldnotes", q: { k: "Approve", q: "Turn on airplane mode in the simulator to reproduce it?", o: ALLOW } },
    { p: "docs", t: "Document the webhooks API", b: "docs/webhooks", ask: "Write the reference page for the webhooks API.",
      say: "The page covers the three events, the signature header and the retry schedule, with an example for each.",
      f: "docs/api/webhooks.md", n: [128, 0], d: [["+", 1, "# Webhooks"], ["+", 3, "Fieldnotes sends a POST for each event you subscribe to."]],
      run: "pnpm docs:build", q: { k: "Question", q: "Show the examples in curl only, or curl and Node?", o: [["curl and Node", "What most integrations use"], ["curl only", "A shorter page"]] } },
    { p: "api-server", t: "Speed up the ingest benchmark", b: "api/ingest-bench", ask: "The ingest benchmark got 20% slower last week. Find the regression.",
      say: "An assertion that should be debug-only ran in release builds. Without it, ingest is back to 41k events a second.",
      f: "src/ingest/batch.rs", n: [3, 6], d: [["-", 77, "    assert!(batch.is_sorted());"], ["+", 77, "    debug_assert!(batch.is_sorted());"]],
      run: "cargo bench ingest", q: { k: "Approve", q: "Run <code>cargo bench ingest</code>? It takes about two minutes.", o: ALLOW } },
    { p: "fieldnotes", t: "Keyboard shortcuts for the editor", b: "fieldnotes/editor-shortcuts", ask: "Add shortcuts for heading levels and checklists in the editor.",
      say: "⌘1 to ⌘3 set the heading level and ⌘⇧L toggles a checklist. They’re listed in the shortcuts sheet.",
      f: "src/editor/keymap.ts", n: [27, 1], d: [[" ", 9, "export const keymap = {"], ["+", 10, '  "Mod-1": setHeading(1),'], ["+", 11, '  "Mod-Shift-l": toggleChecklist,']],
      run: "pnpm test editor", q: { k: "Question", q: "⌘⇧L is “lock note” in the iOS app. Use ⌘⇧C?", o: [["Use ⌘⇧C", "No clash with iOS"], ["Keep ⌘⇧L", "Matches other editors"]] } },
  ];

  /* ---------- State ---------- */
  const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
  const icon = (id, cls = "i") => `<svg class="${cls}" aria-hidden="true"><use href="#${id}"/></svg>`;
  const rnd = (a, b) => a + Math.floor(Math.random() * (b - a + 1));
  const pool = TASKS.slice(10);
  let nextPr = 418;
  let order = 0;
  /* st: run | needs | done | settled. ran: seconds worked on this task. age: seconds in this state.
     wait: seconds it has been the oldest session that needs you (the demo answers on that clock). */
  const sessions = SLOTS.map((agent, id) => ({
    id, agent, task: TASKS[id], st: "run", ran: [22, 9, 0, 14, 31, 6, 18, 27, 0, 0][id], len: [92, 104, 0, 54, 141, 61, 148, 51, 0, 0][id],
    age: 0, wait: 0, order: 0, asked: false, answer: null, pr: null, picked: -1,
  }));
  sessions[1].st = "needs"; sessions[1].order = ++order; sessions[1].asked = true;
  sessions[2].ran = 41; sessions[2].len = 49; sessions[2].asked = true;
  Object.assign(sessions[8], { st: "settled", pr: 416, age: 6, ran: 73, asked: true });
  Object.assign(sessions[9], { st: "settled", pr: 97, age: -8, ran: 51, asked: true });
  let selected = sessions[1];
  let asked = 1;
  let answered = 0;
  let clock = 0;
  let lastUser = 0;

  /* ---------- Markup ---------- */
  frame.innerHTML = `<div class="lw">
    <div class="lw-side">
      <div class="lw-chrome" aria-hidden="true"><span class="lw-lights"><i></i><i></i><i></i></span></div>
      <div class="lw-nav" aria-hidden="true"><span>${icon("a-new")}New session</span><span>${icon("a-pr")}Pull requests<b data-el="prs">2</b></span></div>
      <div class="lw-list" data-el="list"></div>
      <div class="lw-foot" aria-hidden="true"><i></i>Local<kbd>⇧⌘J</kbd><span>Next that needs you</span></div>
    </div>
    <div class="lw-main" data-el="main"></div>
    <div class="lw-pane" data-el="pane" aria-hidden="true"></div>
  </div>`;
  const $ = (name) => frame.querySelector(`[data-el="${name}"]`);
  const list = $("list");
  const main = $("main");
  const pane = $("pane");
  const prsBadge = $("prs");
  const roster = [...document.querySelectorAll("[data-roster] .wings")];
  const rosterText = document.querySelector("[data-roster-text]");
  const count = document.querySelector("[data-live-count]");
  if (count) count.hidden = false;

  const statusHtml = (s) => {
    if (s.st === "run") return '<span class="lw-st run"><span class="wings beat"></span>Running</span>';
    if (s.st === "needs") return '<span class="lw-st needs"><i></i>Needs you</span>';
    return `<span class="lw-st done">${icon("a-check")}Done</span>`;
  };
  const prChip = (s) => (s.pr ? `<span class="lw-pr${s.st === "settled" ? " merged" : ""}">${icon("a-pr")}${s.pr}</span>` : "");
  const rowHtml = (s) => {
    const a = AGENTS[s.agent];
    const t = s.task;
    if (s.st === "settled") return `<span class="lw-l2"><i class="mark ${a.mark}"></i><span class="lw-title">${esc(t.t)}</span>${prChip(s)}</span>`;
    return `<span class="lw-l1"><span class="lw-chip">${esc(t.p[0].toUpperCase())}</span><span class="lw-proj">${esc(t.p)}</span>${statusHtml(s)}</span>
      <span class="lw-l2"><i class="mark ${a.mark}"></i><span class="lw-title">${esc(t.t)}</span></span>
      <span class="lw-l3">${icon("a-branch")}<span class="lw-branch">${esc(t.b)}</span>${prChip(s)}</span>`;
  };

  /* Sidebar rows are kept and moved (not rebuilt), so a session can be seen travelling between groups. */
  const rows = new Map();
  const groups = {};
  for (const [key, label] of [["needs", "Needs you"], ["run", "Running"], ["settled", "Settled"]]) {
    const el = document.createElement("div");
    el.className = "lw-group";
    el.innerHTML = `<span>${label}</span>${icon("a-chev")}`;
    groups[key] = el;
  }
  for (const s of sessions) {
    const el = document.createElement("button");
    el.type = "button";
    el.addEventListener("click", () => { lastUser = Date.now(); select(s); });
    rows.set(s, el);
  }
  const renderList = (animate) => {
    const before = new Map();
    if (animate) for (const el of rows.values()) if (el.isConnected) before.set(el, el.getBoundingClientRect().top);
    const by = (st) => sessions.filter((s) => s.st === st);
    const needs = [...by("needs").sort((a, b) => b.order - a.order), ...by("done").sort((a, b) => b.order - a.order)];
    const next = [];
    for (const [key, items] of [["needs", needs], ["run", by("run")], ["settled", by("settled").sort((a, b) => b.order - a.order)]]) {
      if (!items.length) continue;
      next.push(groups[key]);
      for (const s of items) {
        const el = rows.get(s);
        const sig = `${s.st}|${s.task.t}|${s.pr}`;
        if (el.dataset.sig !== sig) {
          el.dataset.sig = sig;
          el.className = `lw-row${s.st === "settled" ? " settled" : ""}${s.fresh ? " is-new" : ""}`;
          s.fresh = false;
          el.innerHTML = rowHtml(s);
          fillWings(el);
        }
        el.setAttribute("aria-current", String(s === selected));
        el.setAttribute("aria-label", `${s.task.t}, ${AGENTS[s.agent].name}, ${{ run: "running", needs: "needs you", done: "done", settled: "settled" }[s.st]}`);
        next.push(el);
      }
    }
    /* Re-inserting a row restarts its wings, so the list is only touched when the order changed, and the
       wings then go back on the shared clock. */
    if (next.length === list.children.length && next.every((el, i) => list.children[i] === el)) return;
    list.replaceChildren(...next);
    for (const el of list.querySelectorAll(".wings.beat")) joinTheBeat(el);
    if (!animate || reduce) return;
    for (const [el, top] of before) {
      const dy = top - el.getBoundingClientRect().top;
      if (Math.abs(dy) > 1) el.animate([{ transform: `translateY(${dy}px)` }, { transform: "none" }], { duration: 460, easing: "cubic-bezier(0.16, 1, 0.3, 1)" });
    }
  };

  const clockText = (sec) => (sec < 60 ? `${sec}s` : `${Math.floor(sec / 60)}m ${String(sec % 60).padStart(2, "0")}s`);
  const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;
  const toolsText = (s) => `Ran ${plural(1 + Math.floor(s.ran / 9), "command")} · read ${plural(2 + Math.floor(s.ran / 6), "file")} · edited ${plural(1 + Math.floor(s.ran / 14), "file")}`;
  const actText = (s) => [`Read ${s.task.f}`, `Edit ${s.task.f}`, `Run ${s.task.run}`][Math.floor(s.ran / 3) % 3];

  let mainSig = "";
  const renderMain = () => {
    const s = selected;
    const a = AGENTS[s.agent];
    const t = s.task;
    const sig = `${s.id}|${t.t}|${s.st}|${s.answer}`;
    if (sig !== mainSig) {
      mainSig = sig;
      /* What the agent has said so far: its plan while it works, why it stopped when it asks, its summary once done. */
      const said = s.st === "run" || s.st === "needs"
        ? `On it. I’m working in <code>${esc(t.b)}</code> and will open a pull request when the checks pass.`
        : t.say;
      const ask = s.st === "needs" ? `<p class="lw-say">${t.q.k === "Approve" ? "I need your go-ahead for the next step." : "I need a decision from you before I go on."}</p>` : "";
      let tail = "";
      if (s.st === "run") tail = `<p class="lw-work"><span class="wings beat"></span><span data-el="timer"></span><code data-el="act"></code></p>`;
      else if (s.st === "needs") {
        tail = `<div class="lw-ask"><span class="lw-ask-k">${esc(t.q.k)}</span><span class="lw-ask-q">${t.q.q}</span>${t.q.o
          .map(([label, note], i) => `<button type="button" class="lw-opt" data-opt="${i}"><span>${esc(label)}${note ? `<small>${esc(note)}</small>` : ""}</span><kbd>${i + 1}</kbd></button>`)
          .join("")}</div>`;
      } else {
        const merged = s.st === "settled";
        tail = `<p class="lw-say">${merged ? `Pull request #${s.pr} is merged, so this session has settled.` : `Done. I opened pull request #${s.pr}.`}</p>
          <div class="lw-prcard"><span class="lw-prcard-t">${icon("a-pr")}${esc(t.t)}</span><span class="lw-prcard-m"><span>#${s.pr}</span><span>${esc(t.b)}</span><b>CI passed</b><span>${merged ? "Merged" : "Ready for your review"}</span></span></div>`;
      }
      main.innerHTML = `<div class="lw-head"><i class="mark ${a.mark}"></i><span class="lw-title">${esc(t.t)}</span><span class="lw-branch">${icon("a-branch")}${esc(t.b)}</span></div>
        <div class="lw-thread">
          <p class="lw-you">${esc(t.ask)}</p>
          <p class="lw-tools">${icon("a-chev")}<span data-el="tools"></span></p>
          <p class="lw-say">${said}</p>
          ${s.answer ? `<p class="lw-you">${esc(s.answer)}</p>` : ""}
          ${ask}${tail}
        </div>
        <div class="lw-composer" aria-hidden="true"><p>Reply to ${esc(a.name)}…</p>
          <div class="lw-cbar">${icon("a-clip")}<span class="lw-model"><i class="mark ${a.mark}"></i>${esc(a.model ?? a.name)}${a.effort ? `<small>${a.effort}</small>` : ""}</span>${
            s.st === "run" ? `<span class="lw-send">${icon("a-stop")}</span>` : `<span class="lw-send idle">${icon("a-send")}</span>`}</div></div>`;
      fillWings(main);
      // Short conversations start at the top. On narrow screens keep the newest prompt in view.
      const thread = main.querySelector(".lw-thread");
      thread.scrollTop = thread.scrollHeight;
      for (const btn of main.querySelectorAll("[data-opt]")) btn.addEventListener("click", () => { lastUser = Date.now(); pick(s, Number(btn.dataset.opt)); });
    }
    main.querySelector('[data-el="tools"]').textContent = toolsText(s);
    const timer = main.querySelector('[data-el="timer"]');
    if (timer) {
      timer.textContent = `Working · ${clockText(s.ran)}`;
      main.querySelector('[data-el="act"]').textContent = actText(s);
    }
    if (s.picked >= 0) main.querySelector(`[data-opt="${s.picked}"]`)?.classList.add("is-picked");
  };

  let paneSig = "";
  const renderPane = () => {
    const s = selected;
    const t = s.task;
    const sig = `${s.id}|${t.t}|${s.st}`;
    if (sig === paneSig) return;
    paneSig = sig;
    const more = 1 + (t.f.length % 3);
    const ship = s.st === "settled" ? `<span class="off">${icon("a-pr")}#${s.pr} merged</span>`
      : s.st === "done" ? `<span>${icon("a-pr")}#${s.pr} open</span><span class="go">Merge</span>`
      : `<span class="off">Commit</span><span class="off">Open pull request</span>`;
    pane.innerHTML = `<div class="lw-tabs"><span class="on">Changes <b>${more + 1}</b></span><span>Terminal</span><span>Pull request</span></div>
      <div class="lw-files"><div class="lw-file">
        <div class="lw-fh">${icon("a-chev")}<span class="lw-fn"><bdi>${esc(t.f)}</bdi></span><span class="lw-stat"><b>+${t.n[0]}</b> <i>−${t.n[1]}</i></span></div>
        ${t.d.map(([k, n, code]) => `<div class="lw-dl${k === "+" ? " add" : k === "-" ? " del" : ""}"><span>${n}</span><span>${k === "-" ? "−" : k}</span><code>${esc(code)}</code></div>`).join("")}
      </div><p class="lw-more">${plural(more, "more file")} changed</p></div>
      <div class="lw-ship">${ship}</div>`;
  };

  const renderRoster = () => {
    const n = { run: 0, needs: 0, done: 0, settled: 0 };
    sessions.forEach((s, i) => {
      n[s.st]++;
      const el = roster[i];
      if (!el) return;
      const beats = s.st === "run";
      if (beats === el.classList.contains("beat") && (beats || el.dataset.state === s.st)) return;
      el.classList.toggle("beat", beats);
      if (beats) delete el.dataset.state; else el.dataset.state = s.st;
      if (beats) joinTheBeat(el);
    });
    if (rosterText) rosterText.innerHTML = `${n.needs ? `<b>${n.needs} ${n.needs === 1 ? "needs" : "need"} you</b>` : "All quiet"}<span class="mid"> · ${n.run} running</span><span class="long"> · ${n.done + n.settled} finished</span>`;
    if (prsBadge) prsBadge.textContent = String(n.done + 2);
    if (count) {
      count.querySelector('[data-n="asked"]').textContent = String(asked).padStart(2, "0");
      count.querySelector('[data-n="answered"]').textContent = String(answered).padStart(2, "0");
    }
  };

  const render = (moved) => { renderList(moved); renderMain(); renderPane(); renderRoster(); };

  /* ---------- What can happen ---------- */
  function select(s) { selected = s; render(false); }
  function raise(s) { s.st = "needs"; s.age = 0; s.wait = 0; s.order = ++order; s.asked = true; s.picked = -1; asked++; }
  function pick(s, i) {
    if (s.st !== "needs" || s.picked >= 0) return;
    s.picked = i;
    renderMain();
    setTimeout(() => answer(s, i), reduce ? 0 : 420);
  }
  function answer(s, i) {
    if (s.st !== "needs") return;
    s.st = "run"; s.age = 0; s.picked = -1; s.answer = s.task.q.o[i][0]; answered++;
    render(true);
  }
  function finish(s) { s.st = "done"; s.age = 0; s.order = ++order; s.pr = nextPr++; }
  function settle(s) { s.st = "settled"; s.age = 0; s.order = ++order; }
  function restart(s) {
    pool.push(s.task);
    Object.assign(s, { task: pool.shift(), st: "run", ran: 0, len: rnd(70, 120), age: 0, asked: false, answer: null, pr: null, picked: -1 });
    s.fresh = true;
  }

  function tick() {
    clock++;
    let moved = false;
    const idle = Date.now() - lastUser > 12000;
    const waiting = sessions.filter((s) => s.st === "needs").sort((a, b) => a.order - b.order)[0];
    for (const s of sessions) {
      s.age++;
      if (s.st === "run") {
        s.ran++;
        if (s.ran >= s.len) { finish(s); moved = true; }
      } else if (s.st === "done" && s.age >= 12) { settle(s); moved = true; }
      else if (s.st === "settled" && s.age >= 18) { restart(s); moved = true; }
    }
    /* The demo answers for you: it opens the oldest waiting session, then picks its first option. A person
       who is clicking around gets longer before it steps in. */
    if (waiting && waiting.st === "needs" && waiting.picked < 0) {
      waiting.wait++;
      const patience = idle ? 4 : 22;
      if (waiting.wait === patience && selected !== waiting) selected = waiting;
      if (waiting.wait >= patience + 3) pick(waiting, 0);
    }
    /* About every nine seconds, one running agent that hasn't asked yet needs you. Never more than two at once. */
    if (clock % 9 === 5 && sessions.filter((s) => s.st === "needs").length < 2) {
      const ready = sessions.filter((s) => s.st === "run" && !s.asked && s.ran > 5 && s.ran < s.len - 8);
      if (ready.length) { raise(ready[rnd(0, ready.length - 1)]); moved = true; }
    }
    render(moved);
  }

  const demo = frame.closest(".live");
  const toggle = demo.querySelector("[data-demo-toggle]");
  let playing = false;
  let timer;
  const setPlaying = (on) => {
    playing = on;
    clearInterval(timer);
    // Keep the focused row in place during keyboard navigation.
    if (playing) timer = setInterval(() => {
      if (visible && !document.hidden && !frame.querySelector(":focus-visible")) tick();
    }, 1000);
    demo.classList.toggle("is-paused", !on);
    toggle.setAttribute("aria-label", on ? "Pause interactive demo" : "Play interactive demo");
  };
  toggle.hidden = false;
  toggle.addEventListener("click", () => setPlaying(!playing));
  let visible = true;
  if ("IntersectionObserver" in window) new IntersectionObserver(([entry]) => { visible = entry.isIntersecting; }, { threshold: 0.05 }).observe(frame);
  setPlaying(!reduce);
  render(false);
})();
