// A fenced code block: 28px header with the language and the copy and wrap buttons, then
// the code. Colours arrive after the highlighter's lazy chunk loads and never move a line.

import { memo, useEffect, useState, type ReactNode } from "react";
import { IconButton, focusHorizontalOverflow } from "../primitives";
import { highlight, highlightedNow } from "./markdown/highlight";
import type { CodeBlockProps } from "./markdown/Markdown";
import type { CodeNode } from "./markdown/parse";
import { CopyButton } from "./shared";

const LABELS: Record<string, string> = { js: "javascript", ts: "typescript", py: "python", rs: "rust", sh: "shell", bash: "shell", zsh: "shell", yml: "yaml", md: "markdown", rb: "ruby", kt: "kotlin", "c++": "cpp" };

function paint(nodes: readonly CodeNode[]): ReactNode {
  return nodes.map((node, i) =>
    typeof node === "string" ? (
      node
    ) : (
      <span key={i} className={node.scope}>
        {paint(node.children)}
      </span>
    ),
  );
}

export const CodeBlock = memo(function CodeBlock({ code, lang, live }: CodeBlockProps) {
  const [wrap, setWrap] = useState(false);
  const [painted, setPainted] = useState<{ code: string; tree: CodeNode[] } | null>(() => {
    const now = live ? undefined : highlightedNow(code, lang);
    return now ? { code, tree: now } : null;
  });
  useEffect(() => {
    if (live || lang === "") return;
    let on = true;
    highlight(code, lang).then(
      (tree) => on && tree && setPainted({ code, tree }),
      () => undefined,
    );
    return () => {
      on = false;
    };
  }, [code, lang, live]);
  const tree = painted && painted.code === code ? painted.tree : null;
  const language = (Object.hasOwn(LABELS, lang) ? LABELS[lang] : undefined) ?? (lang || "text");
  return (
    <div className="md-code" data-lang={lang} data-wrap={wrap || undefined}>
      <div className="md-code-head" data-nocopy="">
        <span className="md-code-lang">{language}</span>
        <span className="md-code-actions">
          <IconButton icon="wrap-text" label="Wrap long lines" size={24} iconSize={13} pressed={wrap} tooltipSide="top" onClick={() => setWrap(!wrap)} />
          <CopyButton text={code} label="Copy code" />
        </span>
      </div>
      <pre ref={focusHorizontalOverflow} role="group" aria-label={`${language} code`}>
        <code>{tree ? paint(tree) : code}</code>
      </pre>
    </div>
  );
});
