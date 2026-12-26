// Copying a selection out of the transcript as markdown: the rendered elements are read
// back into the markdown that produces them, so a paste elsewhere keeps headings, lists,
// code fences, links and tables, and never carries button labels or timestamps.

/** The slice of the DOM this needs; a real `Node` fits, and so does a plain object in tests. */
export interface NodeLike {
  nodeType: number;
  nodeName: string;
  childNodes: ArrayLike<NodeLike>;
  textContent: string | null;
  getAttribute?(name: string): string | null;
}

const TEXT = 3;
const ELEMENT = 1;

const attr = (node: NodeLike, name: string): string | null => (node.getAttribute ? node.getAttribute(name) : null);
const children = (node: NodeLike): NodeLike[] => Array.from(node.childNodes);
const hasClass = (node: NodeLike, name: string): boolean => (attr(node, "class") ?? "").split(/\s+/).includes(name);

const BLOCK_TAGS = new Set(["P", "PRE", "UL", "OL", "LI", "BLOCKQUOTE", "TABLE", "HR"]);

/** Whether a copied fragment spans block structure. A selection inside one line is left to the browser. */
export function hasBlocks(node: NodeLike): boolean {
  if (node.nodeType === ELEMENT) {
    if (BLOCK_TAGS.has(node.nodeName) || attr(node, "role") === "heading" || attr(node, "data-copy-block") !== null) return true;
  }
  return children(node).some(hasBlocks);
}

function codeSpan(text: string): string {
  const longest = Math.max(0, ...(text.match(/`+/g) ?? []).map((run) => run.length));
  const fence = "`".repeat(longest + 1);
  const pad = text.startsWith("`") || text.endsWith("`") ? " " : "";
  return `${fence}${pad}${text}${pad}${fence}`;
}

function inline(node: NodeLike): string {
  if (node.nodeType === TEXT) return node.textContent ?? "";
  if (node.nodeType !== ELEMENT) return "";
  if (attr(node, "data-nocopy") !== null) return "";
  const inner = () => children(node).map(inline).join("");
  switch (node.nodeName) {
    case "STRONG":
    case "B": {
      const body = inner();
      return body.trim() === "" ? body : `**${body}**`;
    }
    case "EM":
    case "I": {
      const body = inner();
      return body.trim() === "" ? body : `*${body}*`;
    }
    case "DEL":
    case "S":
      return `~~${inner()}~~`;
    case "CODE":
      return codeSpan(node.textContent ?? "");
    case "BR":
      return "\n";
    case "A": {
      const href = attr(node, "href");
      const body = inner();
      if (!href) return body;
      return body === href || `${body}/` === href ? href : `[${body}](${href})`;
    }
    default:
      if (attr(node, "data-md-task") !== null) return `[${attr(node, "data-md-task") === "x" ? "x" : " "}] `;
      return inner();
  }
}

const indent = (text: string, prefix: string): string =>
  text
    .split("\n")
    .map((line, i) => (i === 0 || line === "" ? line : prefix + line))
    .join("\n");

function list(node: NodeLike, ordered: boolean): string {
  const first = Number(attr(node, "start") ?? "1") || 1;
  const items = children(node).filter((c) => c.nodeName === "LI");
  return items
    .map((item, i) => {
      const marker = ordered ? `${first + i}. ` : "- ";
      return marker + indent(listItem(item), " ".repeat(marker.length));
    })
    .join("\n");
}

function listItem(node: NodeLike): string {
  // Inline runs and nested blocks, in order; a nested list starts on its own line.
  const parts: string[] = [];
  let run = "";
  const flush = () => {
    if (run.trim() !== "") parts.push(run.trim());
    run = "";
  };
  const walk = (n: NodeLike) => {
    for (const child of children(n)) {
      if (child.nodeType === ELEMENT && (BLOCK_TAGS.has(child.nodeName) || attr(child, "role") === "heading")) {
        flush();
        const text = block(child).trim();
        if (text !== "") parts.push(text);
      } else if (child.nodeType === ELEMENT && (child.nodeName === "DIV" || hasClass(child, "md-text")) && attr(child, "data-nocopy") === null && attr(child, "data-md-task") === null) {
        walk(child);
      } else {
        run += inline(child);
      }
    }
  };
  walk(node);
  flush();
  const [head, ...rest] = parts;
  if (head === undefined) return "";
  // The task marker and its text belong on one line.
  if (/^\[[ x]\]$/.test(head) && rest.length > 0) return [`${head} ${rest[0]}`, ...rest.slice(1)].join("\n");
  return [head, ...rest].join("\n");
}

function table(node: NodeLike): string {
  const rows: string[][] = [];
  let headerRows = 0;
  const visit = (n: NodeLike, inHead: boolean) => {
    for (const child of children(n)) {
      if (child.nodeName === "TR") {
        rows.push(
          children(child)
            .filter((c) => c.nodeName === "TH" || c.nodeName === "TD")
            .map((cell) => children(cell).map(inline).join("").replace(/\n/g, "<br>").replace(/\|/g, "\\|").trim()),
        );
        if (inHead) headerRows = rows.length;
      } else if (child.nodeType === ELEMENT) {
        visit(child, inHead || child.nodeName === "THEAD");
      }
    }
  };
  visit(node, false);
  const out: string[] = [];
  rows.forEach((cells, i) => {
    out.push(`| ${cells.join(" | ")} |`);
    if (i === Math.max(0, headerRows - 1)) out.push(`|${cells.map(() => " --- ").join("|")}|`);
  });
  return out.join("\n");
}

function findLang(node: NodeLike): string {
  const own = attr(node, "data-lang");
  if (own) return own;
  for (const child of children(node)) {
    if (child.nodeType !== ELEMENT) continue;
    const lang = findLang(child);
    if (lang) return lang;
  }
  return "";
}

function fence(code: string, lang: string): string {
  const body = code.replace(/\n$/, "");
  const longest = Math.max(2, ...(body.match(/^`{3,}/gm) ?? []).map((run) => run.length));
  const ticks = "`".repeat(longest + 1 > 3 ? longest + 1 : 3);
  return `${ticks}${lang}\n${body}\n${ticks}`;
}

/** One block-level node as markdown, without the blank line after it. */
function block(node: NodeLike): string {
  if (node.nodeType === TEXT) return (node.textContent ?? "").trim();
  if (node.nodeType !== ELEMENT) return blocks(children(node));
  if (attr(node, "data-nocopy") !== null) return "";
  const heading = attr(node, "data-md-h");
  if (heading !== null) return `${"#".repeat(Math.min(6, Math.max(1, Number(heading) || 1)))} ${children(node).map(inline).join("").trim()}`;
  if (attr(node, "data-lang") !== null && node.nodeName !== "PRE") {
    const pre = find(node, "PRE");
    return pre ? fence(pre.textContent ?? "", attr(node, "data-lang") ?? "") : "";
  }
  switch (node.nodeName) {
    case "P":
      return children(node).map(inline).join("").trim();
    case "PRE":
      return fence(node.textContent ?? "", findLang(node));
    case "UL":
      return list(node, false);
    case "OL":
      return list(node, true);
    case "LI":
      return `- ${indent(listItem(node), "  ")}`;
    case "BLOCKQUOTE":
      return blocks(children(node))
        .split("\n")
        .map((line) => (line === "" ? ">" : `> ${line}`))
        .join("\n");
    case "TABLE":
      return table(node);
    case "HR":
      return "---";
    default: {
      if (!hasBlocks(node)) return children(node).map(inline).join("").trim();
      return blocks(children(node));
    }
  }
}

function find(node: NodeLike, name: string): NodeLike | undefined {
  for (const child of children(node)) {
    if (child.nodeName === name) return child;
    const deep = child.nodeType === ELEMENT ? find(child, name) : undefined;
    if (deep) return deep;
  }
  return undefined;
}

function blocks(nodes: NodeLike[]): string {
  const out: string[] = [];
  let run = "";
  const flush = () => {
    if (run.trim() !== "") out.push(run.trim());
    run = "";
  };
  for (const node of nodes) {
    const isBlock = node.nodeType === ELEMENT && (hasBlocks(node) || node.nodeName === "DIV" || attr(node, "data-lang") !== null);
    if (!isBlock) {
      run += inline(node);
      continue;
    }
    flush();
    const text = block(node);
    if (text.trim() !== "") out.push(text);
  }
  flush();
  // Consecutive loose list items copied without their list read better as one list.
  return out.reduce((all, text) => (all === "" ? text : /^(- |\d+\. )/.test(text) && /(^|\n)(- |\d+\. )[^\n]*$/.test(all) ? `${all}\n${text}` : `${all}\n\n${text}`), "");
}

/** A copied fragment as markdown. */
export function toMarkdown(fragment: NodeLike): string {
  return blocks(children(fragment)).replace(/\n{3,}/g, "\n\n").trim();
}
