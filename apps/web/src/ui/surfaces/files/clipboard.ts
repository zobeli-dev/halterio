// Copy to the clipboard with a toast that says what happened (Copy path, Copy contents).

import { toast } from "../../primitives";

export async function copyText(text: string, done: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    toast(done);
  } catch {
    toast("Couldn’t copy. The browser didn’t allow it.", { tone: "danger" });
  }
}
