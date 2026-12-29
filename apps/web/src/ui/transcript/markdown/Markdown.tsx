// Markdown as React elements. Nothing here sets HTML: every character of the source
// ends up in a text node or in a vetted `href`, so raw HTML, scripts and event handlers
// in a reply can only ever be read, not run.
//
// This file imports no primitives (they need the bundler), so the renderer can be
// tested as it is. The rich code block comes in through `CodeBlockContext`.

import { createContext, memo, useContext, useRef, type ComponentType, type ReactNode } from "react";
import type { Token, Tokens } from "marked";
import { HostLinkContext, isOwnLocalhost } from "../../surfaces/cloud-screen/links";
import { decodeEntities, fenceLanguage, parseMarkdown, safeHref, type MdBlock, type MdDoc } from "./parse";

export interface CodeBlockProps {
  code: string;
  /** The fence's language word, lower case; empty when none. */
  lang: string;
  /** The block is still growing: do not highlight yet. */
  live: boolean;
}

function PlainCodeBlock({ code, lang }: CodeBlockProps) {
  return (
    <div className="md-code" data-lang={lang || undefined}>
      <pre>
        <code>{code}</code>
      </pre>
    </div>
  );
}

/**
 * Opens a file a reply links to, in the session's Files surface. The transcript provides
 * it; without one, such links stay words. `open` answers false when the link is not a file.
 */
export interface FileLinks {
  isFile(href: string): boolean;
  open(href: string): boolean;
  /** The chip's icon (in its well) and the line the link names, if any (docs/design/file-chips.md). */
  chip?(href: string): { icon?: ReactNode; line?: number };
}
export const FileLinkContext = createContext<FileLinks | null>(null);

/** A link that is not a web link: a file the session can open, or plain words. */
function LocalLink({ href, children }: { href: string; children: ReactNode }) {
  const files = useContext(FileLinkContext);
  if (!files || !files.isFile(href)) return <span className="md-nolink">{children}</span>;
  const chip = files.chip?.(href);
  return (
    <button type="button" className="md-file-link" title={`Open ${href} in Files`} onClick={() => files.open(href)}>
      {chip?.icon !== undefined ? (
        <span className="md-file-well" aria-hidden="true">
          {chip.icon}
        </span>
      ) : null}
      <span className="md-file-name">{children}</span>
      {chip?.line !== undefined ? <span className="md-file-line">{` · L${chip.line}`}</span> : null}
    </button>
  );
}

/** A web link. A localhost page of a session on a Cloud computer opens there (HostLinkContext), not in a tab here. */
function WebLink({ href, title, children }: { href: string; title?: string; children: ReactNode }) {
  const host = useContext(HostLinkContext);
  const there = host !== null && isOwnLocalhost(href);
  return (
    <a
      href={href}
      target="_blank"
      rel="noopener noreferrer"
      title={title ?? (there ? "Open in the Cloud browser" : undefined)}
      onClick={
        there
          ? (e) => {
              e.preventDefault();
              host.open(href);
            }
          : undefined
      }
    >
      {children}
    </a>
  );
}

/** Inline code. Agents write a dev server's address as code: where such a page can open, it is a link. */
function CodeSpan({ text }: { text: string }) {
  const host = useContext(HostLinkContext);
  const code = <code>{text}</code>;
  const href = host !== null && isOwnLocalhost(text) ? safeHref(text) : undefined;
  return href !== undefined ? <WebLink href={href}>{code}</WebLink> : code;
}

/** The component that draws fenced code. The transcript provides one with a header, copy and highlighting. */
export const CodeBlockContext = createContext<ComponentType<CodeBlockProps>>(PlainCodeBlock);

export interface MarkdownProps {
  text: string;
  /** The text is still arriving: parse only its tail on each change. */
  streaming?: boolean;
  className?: string;
}

export const Markdown = memo(function Markdown({ text, streaming = false, className }: MarkdownProps) {
  const doc = useRef<MdDoc | null>(null);
  // Parsing is a pure function of (previous parse, text): keeping the previous parse in a
  // ref is what makes a delta cost its tail, not the whole reply.
  const parsed = (doc.current = parseMarkdown(text, doc.current, !streaming));
  const last = parsed.blocks.length - 1;
  return (
    <div className={className ? `md ${className}` : "md"}>
      {parsed.blocks.map((block, i) => (
        <Block key={i} block={block} live={streaming && i === last} />
      ))}
    </div>
  );
});

const Block = memo(function Block({ block, live }: { block: MdBlock; live: boolean }) {
  return renderBlock(block.token, live);
});

function renderBlocks(tokens: readonly Token[] | undefined, live: boolean): ReactNode {
  if (!tokens) return null;
  const last = tokens.length - 1;
  return tokens.map((token, i) => <BlockNode key={i} token={token} live={live && i === last} />);
}

function BlockNode({ token, live }: { token: Token; live: boolean }) {
  return renderBlock(token, live);
}

function renderBlock(token: Token, live: boolean): ReactNode {
  switch (token.type) {
    case "space":
    case "def":
      return null;
    case "heading": {
      const t = token as Tokens.Heading;
      const level = Math.min(4, Math.max(1, t.depth));
      return (
        <div role="heading" aria-level={Math.min(6, t.depth + 2)} className={`md-h md-h${level}`} data-md-h={t.depth}>
          {renderInline(t.tokens)}
        </div>
      );
    }
    case "paragraph":
      return <p>{renderInline((token as Tokens.Paragraph).tokens)}</p>;
    case "text": {
      const t = token as Tokens.Text;
      return <span className="md-text">{t.tokens ? renderInline(t.tokens) : decodeEntities(t.text)}</span>;
    }
    case "code": {
      const t = token as Tokens.Code;
      return <Code code={t.text} lang={fenceLanguage(t.lang)} live={live} />;
    }
    case "blockquote":
      return <blockquote>{renderBlocks((token as Tokens.Blockquote).tokens, live)}</blockquote>;
    case "list":
      return <List list={token as Tokens.List} live={live} />;
    case "table":
      return <Table table={token as Tokens.Table} />;
    case "hr":
      return <hr />;
    case "html":
      // Raw HTML is shown as the characters it is.
      return <p className="md-raw">{(token as Tokens.HTML).text.trim()}</p>;
    default: {
      const t = token as Tokens.Generic;
      if (Array.isArray(t.tokens)) return <p>{renderInline(t.tokens as Token[])}</p>;
      return typeof t.text === "string" ? <p>{t.text}</p> : null;
    }
  }
}

function Code(props: CodeBlockProps) {
  const CodeBlock = useContext(CodeBlockContext);
  return <CodeBlock {...props} />;
}

function List({ list, live }: { list: Tokens.List; live: boolean }) {
  const lastItem = list.items.length - 1;
  const items = list.items.map((item, i) => (
    <li key={i} className={item.task ? "md-task" : undefined}>
      {item.task ? (
        <span className="md-check" role="checkbox" aria-checked={item.checked === true} aria-disabled="true" data-checked={item.checked === true || undefined} data-md-task={item.checked ? "x" : " "} />
      ) : null}
      {item.loose || item.tokens.length > 1 ? <div className="md-li-body">{renderItem(item, live && i === lastItem)}</div> : renderItem(item, live && i === lastItem)}
    </li>
  ));
  if (list.ordered) {
    const start = typeof list.start === "number" && list.start !== 1 ? list.start : undefined;
    return <ol start={start}>{items}</ol>;
  }
  return <ul className={list.items.some((item) => item.task) ? "md-tasks" : undefined}>{items}</ul>;
}

function renderItem(item: Tokens.ListItem, live: boolean): ReactNode {
  const last = item.tokens.length - 1;
  return item.tokens.map((token, i) => {
    // A loose item's text is a paragraph; a tight item's is a run of inline text.
    if (token.type === "text" && item.loose) return <p key={i}>{renderInline((token as Tokens.Text).tokens ?? [token])}</p>;
    return <BlockNode key={i} token={token} live={live && i === last} />;
  });
}

function Table({ table }: { table: Tokens.Table }) {
  const align = (a: string | null) => (a === "center" || a === "right" ? a : undefined);
  return (
    <div className="md-table-wrap" role="region" aria-label="Table" tabIndex={0}>
      <table className="md-table">
        <thead>
          <tr>
            {table.header.map((cell, i) => (
              <th key={i} scope="col" style={{ textAlign: align(cell.align) }}>
                {renderInline(cell.tokens)}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {table.rows.map((row, r) => (
            <tr key={r}>
              {row.map((cell, i) => (
                <td key={i} style={{ textAlign: align(cell.align) }}>
                  {renderInline(cell.tokens)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function renderInline(tokens: readonly Token[] | undefined): ReactNode {
  if (!tokens || tokens.length === 0) return null;
  if (tokens.length === 1) return renderInlineToken(tokens[0] as Token, 0);
  return tokens.map(renderInlineToken);
}

function renderInlineToken(token: Token, key: number): ReactNode {
  switch (token.type) {
    case "text": {
      const t = token as Tokens.Text;
      return t.tokens && t.tokens.length > 0 ? <span key={key}>{renderInline(t.tokens)}</span> : decodeEntities(t.text);
    }
    case "escape":
      return (token as Tokens.Escape).text;
    case "strong":
      return <strong key={key}>{renderInline((token as Tokens.Strong).tokens)}</strong>;
    case "em":
      return <em key={key}>{renderInline((token as Tokens.Em).tokens)}</em>;
    case "del":
      return <del key={key}>{renderInline((token as Tokens.Del).tokens)}</del>;
    case "codespan":
      return <CodeSpan key={key} text={(token as Tokens.Codespan).text} />;
    case "br":
      return <br key={key} />;
    case "link": {
      const t = token as Tokens.Link;
      const href = safeHref(t.href);
      const body = renderInline(t.tokens) ?? t.text;
      if (href === undefined) {
        // Not a link we will follow (a relative path, or a scheme that runs code): a file the
        // session can open, or the words.
        return (
          <LocalLink key={key} href={t.href}>
            {body}
          </LocalLink>
        );
      }
      return (
        <WebLink key={key} href={href} title={t.title ?? undefined}>
          {body}
        </WebLink>
      );
    }
    case "image": {
      // Images in a reply are not fetched (they would tell a third party the page was
      // read, and `data:` images are a classic way in): show a link to it instead.
      const t = token as Tokens.Image;
      const href = safeHref(t.href);
      const label = t.text || t.title || "Image";
      if (href === undefined) {
        return (
          <span key={key} className="md-nolink">
            {label}
          </span>
        );
      }
      return (
        <a key={key} href={href} target="_blank" rel="noopener noreferrer" title={t.title ?? undefined} className="md-image-link">
          {label}
        </a>
      );
    }
    case "html": {
      const text = (token as Tokens.HTML).text;
      // The one tag replies lean on (line breaks inside table cells); everything else is text.
      return /^<br\s*\/?>$/i.test(text.trim()) ? <br key={key} /> : text;
    }
    default: {
      const t = token as Tokens.Generic;
      if (Array.isArray(t.tokens) && t.tokens.length > 0) return <span key={key}>{renderInline(t.tokens as Token[])}</span>;
      return typeof t.text === "string" ? t.text : null;
    }
  }
}
