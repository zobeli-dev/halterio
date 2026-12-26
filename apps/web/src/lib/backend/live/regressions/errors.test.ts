// Regression tests from the protocol review of the live backend (before the first PR):
// each asserts the behaviour a review found missing.
import { expect, test } from "bun:test";
import { userError } from "../../../backend/errors";

test("a dial that failed for want of network is not reported as the computer being offline", () => {
  // What RelayLink.drop() rejects a waiting call with after a connect timeout or a lost socket.
  for (const raw of ["peer mac: unreachable (cannot reach device mac: connect timed out)", "peer mac: unreachable (connection lost)", "peer mac: unreachable (cannot reach device mac)"]) {
    const e = userError("send the message", new Error(raw), { deviceName: "Studio" });
    console.log(`${raw} -> ${e.code}: ${e.message}`);
    expect(e.code).not.toBe("deviceOffline");
  }
});

test("an engine's readable refusal is shown as it is, colons and all; technical text never is", () => {
  const start = (raw: string) => userError("start the session", new Error(raw));
  const shown: [string, string][] = [
    ["Couldn’t open acme/app: GitHub isn’t connected for this device — connect it in Settings → Cloud", "Couldn’t open acme/app: GitHub isn’t connected for this device — connect it in Settings → Cloud."],
    ["Couldn't open acme/app: the Halterio GitHub App can't reach it.", "Couldn’t open acme/app: the Halterio GitHub App can’t reach it."],
    ["Couldn’t start Cloud computer: Boat is at capacity.", "Couldn’t start Cloud computer: Boat is at capacity."],
    ["Couldn’t start the chat: that Cloud computer is no longer on your account.", "Couldn’t start the chat: that Cloud computer is no longer on your account."],
    ["Can’t reach the Cloud computer: it may still be starting: try again in a minute", "Can’t reach the Cloud computer: it may still be starting: try again in a minute."],
    ["capability error: Couldn’t clone acme/app: not found", "Couldn’t clone acme/app: not found."],
    ["Couldn’t start the chat: demo has no GitHub repository for Cloud computer to clone.", "Couldn’t start the chat: demo has no GitHub repository for Cloud computer to clone."],
    [
      "Claude Code isn't signed in on Cloud computer. Connect your Claude plan once and every Cloud computer uses it, or sign in on it in Settings → Cloud or add an API key in Settings → Providers, then try again.",
      "Couldn’t start the session. Claude Code isn’t signed in on Cloud computer. Connect your Claude plan once and every Cloud computer uses it, or sign in on it in Settings → Cloud or add an API key in Settings → Providers, then try again.",
    ],
    ["The Cloud computer is still starting: try again in a minute.", "Couldn’t start the session. The Cloud computer is still starting: try again in a minute."],
  ];
  for (const [raw, sentence] of shown) {
    const e = start(raw);
    expect(e.code).toBe("rejected");
    expect(e.message).toBe(sentence);
  }
  const hidden = [
    "Error: invalid type: map, expected a string at line 1 column 2",
    "Couldn’t place the chat: called `Option::unwrap()` on a `None` value",
    "Couldn’t read: No such file or directory (os error 2)",
    "Couldn’t place {\"chatId\":1}",
    "github_not_connected: GitHub isn't connected",
  ];
  for (const raw of hidden) expect(start(raw).message).not.toContain(raw.slice(0, 20));
  // Transport failures keep their own sentences.
  expect(start("transport: no reply from device mac for Mutate within 30s").code).toBe("timeout");
  expect(start("unknown method: ListGithubRepos").code).toBe("outdated");
});
