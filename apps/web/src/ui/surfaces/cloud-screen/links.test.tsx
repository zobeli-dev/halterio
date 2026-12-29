import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import type { CloudComputer } from "../../../lib/model/types";
import { Markdown } from "../../transcript/markdown/Markdown";
import { HostLinkContext, isOwnLocalhost, linkAddress, opensLinks, pendingLink, takeLink } from "./links";

test("a page on whichever computer opens it", () => {
  for (const url of ["http://localhost:5173/", "https://localhost/", "http://127.0.0.1:8000/a?b", "http://0.0.0.0:8000", "http://[::1]:3000/", "http://web.localhost:3000/"]) expect(isOwnLocalhost(url)).toBe(true);
  for (const url of ["https://example.com/", "http://localhost.example.com/", "http://192.168.1.4:5173/", "ftp://localhost/", "localhost:3000", ""]) expect(isOwnLocalhost(url)).toBe(false);
});

test("what is typed becomes an address the edge takes, or none", () => {
  expect(linkAddress(" localhost:3000/a?b=1 ")).toBe("http://localhost:3000/a?b=1");
  expect(linkAddress("127.0.0.1:8000")).toBe("http://127.0.0.1:8000/");
  expect(linkAddress("example.com/x")).toBe("https://example.com/x");
  expect(linkAddress("http://example.com")).toBe("http://example.com/");
  for (const bad of ["", "two words", "mailto:a@b.c", "javascript:alert(1)", "file:///etc/passwd", "https://u:p@example.com"]) expect(linkAddress(bad)).toBeUndefined();
});

test("only a Cloud computer with a browser opens them", () => {
  const cc: CloudComputer = { id: "cc-1", name: "Cloud computer", state: "stopped", machine: "", createdAt: 0, deviceId: "dev" };
  expect(opensLinks(cc)).toBe(true);
  expect(opensLinks({ ...cc, screen: false })).toBe(false);
  expect(opensLinks(null)).toBe(false);
});

test("a link reaches only its own computer's Cloud browser, once", () => {
  pendingLink.set({ deviceId: "dev", url: "http://localhost:1/" });
  expect(takeLink("other")).toBeUndefined();
  expect(takeLink("dev")).toBe("http://localhost:1/");
  expect(takeLink("dev")).toBeUndefined();
});

describe("in a reply", () => {
  const text = "[the app](http://localhost:5173/) at `http://localhost:5173/a`, not `localhost` or [docs](https://example.com/)";
  const there = (value: { open(href: string): void } | null) =>
    renderToStaticMarkup(
      <HostLinkContext.Provider value={value}>
        <Markdown text={text} />
      </HostLinkContext.Provider>,
    );

  test("a localhost page on a Cloud computer is a link, also when written as code", () => {
    const html = there({ open: () => {} });
    expect(html).toContain('href="http://localhost:5173/" target="_blank" rel="noopener noreferrer" title="Open in the Cloud browser">the app</a>');
    expect(html).toContain('href="http://localhost:5173/a" target="_blank" rel="noopener noreferrer" title="Open in the Cloud browser"><code>');
    expect(html).toContain("<code>localhost</code>");
    expect(html).toContain('<a href="https://example.com/" target="_blank" rel="noopener noreferrer">docs</a>');
  });

  test("anywhere else it is a plain link, and code stays code", () => {
    const html = there(null);
    expect(html).toContain('<a href="http://localhost:5173/" target="_blank" rel="noopener noreferrer">the app</a>');
    expect(html).toContain("<code>http://localhost:5173/a</code>");
  });
});
