// Telling "this page is older than the server" from a real crash.
//
// The app's surfaces and pages are separate chunks, fetched on first use, and their file
// names carry a content hash. After a deploy the server only has the new names, so a page
// that was opened before the deploy asks for a chunk that is gone, and the import rejects.
// That is not a bug in the part that failed to draw: the cure is to load the page again.

/** What each browser's rejected `import()` and Vite's CSS preload say. */
const CHUNK_ERRORS = [
  /Failed to fetch dynamically imported module/i, // Chromium
  /error loading dynamically imported module/i, // Firefox
  /Importing a module script failed/i, // Safari
  /Unable to preload CSS/i, // Vite's preload helper
  /is not a valid JavaScript MIME type/i, // a fallback page served in the chunk's place
];

/** Whether `error` is a chunk that could not be fetched (a page older than the deploy, or no network). */
export function isChunkLoadError(error: unknown): boolean {
  const message = error instanceof Error ? error.message : typeof error === "string" ? error : "";
  return CHUNK_ERRORS.some((re) => re.test(message));
}
