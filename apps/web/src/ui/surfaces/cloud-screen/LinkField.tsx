// The Cloud browser's "open a link" field (the desktop's cloud_screen/link_bar.rs). The
// stream takes no paste, so an address goes to the computer through the edge.

import { useEffect, useState } from "react";
import { useStore } from "../../../lib/store";
import { IconButton, TextField } from "../../primitives";
import { linkAddress } from "./links";
import { NO_LINK, type ScreenController } from "./machine";

export const NOT_AN_ADDRESS = "Enter a website or localhost address.";
const IDLE = { get: () => NO_LINK, subscribe: () => () => {} };

export function LinkField({ controller }: { controller: ScreenController | undefined }) {
  const { queued, sent } = useStore(controller?.link ?? IDLE);
  const [text, setText] = useState("");
  // A link clicked elsewhere shows here while it waits.
  useEffect(() => {
    if (queued !== undefined) setText(queued);
  }, [queued]);
  // One that opened frees the field, unless the next address is being typed.
  useEffect(() => {
    if (sent !== undefined) setText((now) => (now === sent.url ? "" : now));
  }, [sent]);
  return (
    <form
      className="cs-link"
      onSubmit={(e) => {
        e.preventDefault();
        const url = linkAddress(text);
        if (url === undefined) controller?.setLinkProblem(NOT_AN_ADDRESS);
        else {
          setText(url);
          controller?.openLink(url);
        }
      }}
    >
      <TextField
        size="sm"
        className="cs-link-field"
        aria-label="Open a link in the Cloud browser"
        placeholder="Open a link or localhost:3000"
        value={text}
        autoCapitalize="off"
        onChange={(e) => {
          setText(e.target.value);
          controller?.setLinkProblem(undefined);
        }}
      />
      {text.trim() !== "" ? <IconButton type="submit" icon="arrow-right" size={24} iconSize={13} label="Open the link" /> : null}
    </form>
  );
}

/** Why the last link didn't open, under the toolbar. */
export function LinkProblem({ controller }: { controller: ScreenController | undefined }) {
  const { problem } = useStore(controller?.link ?? IDLE);
  return problem !== undefined ? (
    <div className="rp-strip" role="alert">
      <span className="rp-strip-text">{problem}</span>
    </div>
  ) : null;
}
