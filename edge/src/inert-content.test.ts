import { describe, expect, it } from "vitest";
import { inertContentType, inertHeaders } from "./inert-content";

// E-01 (docs/security/account-remote-review.md): uploads served back from
// the edge's own origin must never render as a page.
describe("inert sidecar responses", () => {
  it("keeps the types clients upload and turns anything else into bytes", () => {
    expect(inertContentType("text/plain; charset=utf-8")).toBe("text/plain; charset=utf-8");
    expect(inertContentType("TEXT/PLAIN")).toBe("text/plain; charset=utf-8");
    expect(inertContentType("application/json")).toBe("application/json");
    expect(inertContentType("application/json; charset=utf-8")).toBe("application/json");
    expect(inertContentType("application/octet-stream")).toBe("application/octet-stream");
    for (const hostile of ["text/html", "text/html; charset=utf-8", "image/svg+xml", "application/xhtml+xml", "text/xml", "text/javascript", "", "garbage"]) {
      expect(inertContentType(hostile), hostile).toBe("application/octet-stream");
    }
    expect(inertContentType(null)).toBe("application/octet-stream");
    expect(inertContentType(undefined)).toBe("application/octet-stream");
  });

  it("adds nosniff, a sandbox CSP and attachment", () => {
    const headers = inertHeaders("text/html");
    expect(headers.get("content-type")).toBe("application/octet-stream");
    expect(headers.get("x-content-type-options")).toBe("nosniff");
    expect(headers.get("content-security-policy")).toBe("sandbox; default-src 'none'");
    expect(headers.get("content-disposition")).toBe("attachment");
  });
});
