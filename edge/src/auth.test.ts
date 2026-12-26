import { createLocalJWKSet, exportJWK, generateKeyPair, SignJWT } from "jose";
import { describe, expect, it } from "vitest";
import { bearerFromRequest, verifyWorkosJwt, WORKOS_JWT_ALGORITHMS } from "./auth";

// E-02 (docs/security/account-remote-review.md): an access token in a URL
// lands in logs and history. Only WebSocket upgrades may carry one.
describe("bearerFromRequest", () => {
  it("takes the Authorization header on any request", () => {
    const request = new Request("https://edge.test/cloud/org1", { headers: { authorization: "Bearer abc" } });
    expect(bearerFromRequest(request)).toBe("abc");
  });

  it("ignores ?token= on a plain request", () => {
    expect(bearerFromRequest(new Request("https://edge.test/blob/c1/p1?token=abc"))).toBeUndefined();
    expect(
      bearerFromRequest(new Request("https://edge.test/blob/c1/p1?token=abc", { method: "PUT", body: "x" }))
    ).toBeUndefined();
  });

  it("takes ?token= on a WebSocket upgrade", () => {
    const upgrade = (value: string) =>
      new Request("https://edge.test/chat2/c1/ws?token=abc&device=d1", { headers: { upgrade: value } });
    expect(bearerFromRequest(upgrade("websocket"))).toBe("abc");
    expect(bearerFromRequest(upgrade("WebSocket"))).toBe("abc");
    expect(bearerFromRequest(upgrade("h2c"))).toBeUndefined();
  });
});

// E-09: a WorkOS access token verifies only with the algorithm WorkOS signs
// with, whatever else a key set holds.
describe("verifyWorkosJwt", () => {
  const ISSUER = "https://api.workos.com/user_management/client_test";
  const sign = async (alg: string, kid: string) => {
    const { privateKey, publicKey } = await generateKeyPair(alg, { extractable: true });
    const jwk = { ...(await exportJWK(publicKey)), kid, alg };
    const token = await new SignJWT({ sid: "s1", org_id: "org1" })
      .setProtectedHeader({ alg, kid })
      .setSubject("user_1")
      .setIssuer(ISSUER)
      .setIssuedAt()
      .setExpirationTime("5m")
      .sign(privateKey);
    return { jwk, token };
  };

  it("pins RS256", () => {
    expect(WORKOS_JWT_ALGORITHMS).toEqual(["RS256"]);
  });

  it("accepts an RS256 token and refuses another algorithm from the same key set", async () => {
    const rsa = await sign("RS256", "rsa");
    const ec = await sign("ES256", "ec");
    const keys = createLocalJWKSet({ keys: [rsa.jwk, ec.jwk] });
    expect(await verifyWorkosJwt(rsa.token, keys, ISSUER)).toEqual({
      userId: "user_1",
      sessionId: "s1",
      orgId: "org1",
      kind: "user"
    });
    expect(await verifyWorkosJwt(ec.token, keys, ISSUER)).toBeUndefined();
  });
});
