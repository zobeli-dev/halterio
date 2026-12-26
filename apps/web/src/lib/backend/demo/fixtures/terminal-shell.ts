// A small scripted shell for the demo's terminals (../apis/terminal.ts): enough of a
// zsh to show the Terminal surface in `?demo=1` with no engine. It takes the bytes a
// terminal sends (keys, pastes, query replies) and writes back what a shell would: echo,
// line editing, a prompt, and a handful of canned commands. Pure: output goes to `emit`,
// pacing to `sleep`, so tests drive it directly.
//
// Commands: help, pwd, ls, cd, echo, whoami, date, clear, git status, git log, gh pr view,
// cargo test, seq N, top (the alternate screen; q leaves), exit.

const ESC = "\x1b";
const enc = new TextEncoder();

export interface FakeShellOptions {
  cwd: string;
  branch?: string;
  user?: string;
  host?: string;
  now: () => number;
  /** Scripted delay; resolves false when the demo is over (stop writing). */
  sleep: (ms: number) => Promise<boolean>;
  emit: (bytes: Uint8Array) => void;
  exit: (code: number) => void;
}

const FILES = ["Cargo.lock", "Cargo.toml", "README.md", "crates", "docs", "scripts", "src", "tests"];

export class FakeShell {
  private line = "";
  private cwd: string;
  private busy = false;
  private exited = false;
  /** In `top`: the alternate screen is showing; `q` leaves it. */
  private screen: { stop: () => void } | undefined;
  /** An escape sequence is being skipped (arrow keys, query replies, bracketed-paste marks). */
  private escape: "" | "esc" | "csi" | "osc" = "";
  cols = 80;
  rows = 24;

  constructor(private readonly o: FakeShellOptions) {
    this.cwd = o.cwd;
  }

  /** The greeting and the first prompt. */
  start(): void {
    this.out(`${ESC}[90mLast login: ${new Date(this.o.now() - 3_600_000).toUTCString()} on ttys004${ESC}[0m\r\n`);
    this.prompt();
  }

  /** Bytes from the terminal. */
  input(bytes: Uint8Array): void {
    if (this.exited) return;
    const text = new TextDecoder().decode(bytes);
    for (const ch of text) this.key(ch);
  }

  resize(cols: number, rows: number): void {
    this.cols = cols;
    this.rows = rows;
  }

  dispose(): void {
    this.exited = true;
    this.screen?.stop();
  }

  private key(ch: string): void {
    // Skip escape sequences: CSI ends at a final byte 0x40–0x7e, OSC at BEL or ST.
    if (this.escape === "esc") {
      this.escape = ch === "[" ? "csi" : ch === "]" ? "osc" : "";
      return;
    }
    if (this.escape === "csi") {
      if (ch >= "@" && ch <= "~") this.escape = "";
      return;
    }
    if (this.escape === "osc") {
      if (ch === "\x07" || ch === "\\") this.escape = "";
      return;
    }
    if (ch === ESC) {
      this.escape = "esc";
      return;
    }
    if (this.screen) {
      if (ch === "q" || ch === "\x03") this.screen.stop();
      return;
    }
    if (this.busy) {
      if (ch === "\x03") this.busy = false;
      return;
    }
    switch (ch) {
      case "\r":
      case "\n": {
        const line = this.line;
        this.line = "";
        this.out("\r\n");
        void this.run(line.trim());
        return;
      }
      case "\x7f":
      case "\b":
        if (this.line.length > 0) {
          this.line = [...this.line].slice(0, -1).join("");
          this.out("\b \b");
        }
        return;
      case "\x03":
        this.line = "";
        this.out("^C\r\n");
        this.prompt();
        return;
      case "\x04":
        if (this.line === "") void this.run("exit");
        return;
      case "\x0c":
        this.out(`${ESC}[H${ESC}[2J`);
        this.prompt();
        this.out(this.line);
        return;
      case "\t":
        return;
      default:
        if (ch < " ") return;
        this.line += ch;
        this.out(ch);
    }
  }

  private async run(line: string): Promise<void> {
    const [cmd = "", ...args] = line.split(/\s+/);
    this.busy = true;
    try {
      await this.command(cmd, args, line);
    } finally {
      this.busy = false;
    }
    if (!this.exited && !this.screen) this.prompt();
  }

  private async command(cmd: string, args: string[], line: string): Promise<void> {
    switch (cmd) {
      case "":
        return;
      case "help":
        this.out("This is the demo’s shell. Try: pwd, ls, git status, git log, gh pr view, cargo test, seq 2000, top, clear, exit\r\n");
        return;
      case "pwd":
        this.out(`${this.cwd}\r\n`);
        return;
      case "ls":
        this.out(FILES.map((f) => (f.includes(".") ? f : `${ESC}[1;34m${f}${ESC}[0m`)).join("  ") + "\r\n");
        return;
      case "cd":
        if (args[0] === "..") this.cwd = this.cwd.split("/").slice(0, -1).join("/") || "/";
        else if (args[0] && FILES.includes(args[0]) && !args[0].includes(".")) this.cwd = `${this.cwd}/${args[0]}`;
        else if (args[0] === undefined || args[0] === "~") this.cwd = this.o.cwd;
        else this.out(`cd: no such file or directory: ${args[0]}\r\n`);
        return;
      case "echo":
        this.out(`${line.slice(5)}\r\n`);
        return;
      case "whoami":
        this.out(`${this.o.user ?? "mara"}\r\n`);
        return;
      case "date":
        this.out(`${new Date(this.o.now()).toString()}\r\n`);
        return;
      case "clear":
        this.out(`${ESC}[H${ESC}[2J${ESC}[3J`);
        return;
      case "git":
        return this.git(args);
      case "gh":
        if (args[0] === "pr") {
          this.out(`${ESC}[1mFix flaky relay reconnect test${ESC}[0m #42\r\n${ESC}[32mOpen\x1b[0m • mara wants to merge 3 commits into main from ${this.o.branch ?? "main"}\r\n\r\n`);
          this.out(`View this pull request on GitHub: https://github.com/kestrel-dev/kestrel/pull/42\r\n`);
          return;
        }
        this.out("gh: try `gh pr view`\r\n");
        return;
      case "cargo":
        return this.cargoTest();
      case "seq": {
        const n = Math.min(100_000, Math.max(1, Number(args[0]) || 100));
        for (let i = 1; i <= n; i += 500) {
          let chunk = "";
          for (let j = i; j < Math.min(i + 500, n + 1); j++) chunk += `${j}\r\n`;
          this.out(chunk);
          if (!this.busy || !(await this.o.sleep(4))) return;
        }
        return;
      }
      case "top":
        return this.top();
      case "exit":
        this.exited = true;
        this.out("logout\r\n");
        this.o.exit(0);
        return;
      default:
        this.out(`zsh: command not found: ${cmd}\r\n`);
    }
  }

  private git(args: string[]): void {
    if (args[0] === "status") {
      this.out(`On branch ${this.o.branch ?? "main"}\r\nChanges not staged for commit:\r\n`);
      this.out(`\t${ESC}[31mmodified:   crates/relay/src/reconnect.rs${ESC}[0m\r\n\t${ESC}[31mmodified:   crates/relay/tests/reconnect.rs${ESC}[0m\r\n\r\n`);
      this.out(`no changes added to commit (use "git add" and/or "git commit -a")\r\n`);
      return;
    }
    if (args[0] === "log") {
      const rows = [
        ["9c1f2ab", "Wait for the listener before dialing"],
        ["41d07e3", "Pick a free port per test"],
        ["e3b9c40", "Log the reconnect attempt number"],
      ];
      for (const [sha, subject] of rows) this.out(`${ESC}[33m${sha}${ESC}[0m ${subject}\r\n`);
      return;
    }
    this.out(`git: '${args[0] ?? ""}' is not a git command in this demo.\r\n`);
  }

  private async cargoTest(): Promise<void> {
    const steps: [number, string][] = [
      [300, `   ${ESC}[1;32mCompiling${ESC}[0m kestrel-relay v0.4.0 (${this.cwd}/crates/relay)`],
      [900, `    ${ESC}[1;32mFinished${ESC}[0m \`test\` profile [unoptimized + debuginfo] target(s) in 2.41s`],
      [120, `     ${ESC}[1;32mRunning${ESC}[0m tests/reconnect.rs`],
      [80, ""],
      [60, "running 4 tests"],
      [140, `test reconnects_after_close ... ${ESC}[32mok${ESC}[0m`],
      [160, `test reconnect_backs_off ... ${ESC}[32mok${ESC}[0m`],
      [180, `test resumes_after_seq ... ${ESC}[32mok${ESC}[0m`],
      [220, `test survives_port_reuse ... ${ESC}[32mok${ESC}[0m`],
      [60, ""],
      [40, `test result: ${ESC}[32mok${ESC}[0m. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.62s`],
    ];
    for (const [ms, text] of steps) {
      if (!(await this.o.sleep(ms)) || !this.busy) return;
      this.out(`${text}\r\n`);
    }
  }

  /** A full-screen program: the alternate screen, redrawn every second until `q` or ^C. */
  private top(): Promise<void> {
    return new Promise((resolve) => {
      let running = true;
      this.screen = {
        stop: () => {
          if (!running) return;
          running = false;
          this.screen = undefined;
          this.out(`${ESC}[?25h${ESC}[?1049l`);
          resolve();
        },
      };
      this.out(`${ESC}[?1049h${ESC}[?25l`);
      void (async () => {
        for (let tick = 0; running; tick++) {
          this.drawTop(tick);
          const at = Date.now();
          if (!(await this.o.sleep(1000))) return;
          // At demo speed 0 sleeping does not wait: hold this frame until `q`.
          if (Date.now() - at < 20) return;
        }
      })();
    });
  }

  private drawTop(tick: number): void {
    const procs: [number, string, number][] = [
      [4182, "cargo", 61.2],
      [4190, "rustc", 48.7],
      [977, "halterio", 3.1],
      [512, "zsh", 0.4],
      [1, "launchd", 0.1],
    ];
    const lines = [
      `${ESC}[7m top — demo ${" ".repeat(Math.max(0, this.cols - 18))}q quit ${ESC}[0m`,
      `Processes: 412 total, 3 running   Load Avg: ${(2 + Math.sin(tick / 3)).toFixed(2)}, 1.84, 1.72`,
      `CPU usage: ${(20 + (tick % 7) * 3).toFixed(1)}% user, 6.4% sys`,
      "",
      `${ESC}[1m  PID COMMAND        %CPU${ESC}[0m`,
      ...procs.map(([pid, name, cpu]) => `${String(pid).padStart(5)} ${name.padEnd(14)} ${(cpu + ((tick * 7 + pid) % 5)).toFixed(1).padStart(5)}`),
    ];
    let out = `${ESC}[H${ESC}[2J`;
    for (const [i, l] of lines.entries()) out += `${ESC}[${i + 1};1H${l}`;
    this.out(out);
  }

  private prompt(): void {
    const base = this.cwd.split("/").filter(Boolean).at(-1) ?? "/";
    const branch = this.o.branch ? ` ${ESC}[90mon${ESC}[0m ${ESC}[35m${this.o.branch}${ESC}[0m` : "";
    // OSC 2: the title a real shell sets, which the tab shows.
    this.out(`${ESC}]2;${this.o.user ?? "mara"}@${this.o.host ?? "studio"}: ${base}\x07${ESC}[1;36m${base}${ESC}[0m${branch}\r\n${ESC}[32m❯${ESC}[0m `);
  }

  private out(text: string): void {
    this.o.emit(enc.encode(text));
  }
}
