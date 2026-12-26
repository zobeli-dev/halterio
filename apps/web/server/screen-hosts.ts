// The hosts a Cloud computer's screen may play from, by cloud provider: the server's CSP
// (`frame-src`) and the page's own check before it frames one read this list. A provider
// without screens isn't here. Name a provider's own machine domain, never a shared one.

const SCREEN_DOMAINS: Readonly<Record<string, string>> = {
  boat: "on.boat.dev",
};

/** CSP sources for the screens' frames. */
export const SCREEN_SOURCES: readonly string[] = Object.values(SCREEN_DOMAINS).map((domain) => `https://*.${domain}`);

/** Whether a host is one of a provider's machines. */
export const isScreenHost = (hostname: string): boolean => Object.values(SCREEN_DOMAINS).some((domain) => hostname.endsWith(`.${domain}`));
