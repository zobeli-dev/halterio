/** Only http(s) links are ever put in an href or opened: a URL from an engine or another device can be anything. */
export function safeUrl(raw: string | undefined | null): string | undefined {
  if (!raw) return undefined;
  return /^https?:\/\/[^\s]+$/i.test(raw) ? raw : undefined;
}
