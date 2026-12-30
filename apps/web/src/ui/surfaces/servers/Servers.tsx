// Servers: a row per dev server running in the session's project, as the desktop's
// session card lists them: its address, and who started it and what it is. The servers
// listen on the session's computer, so a row copies its address; on a Cloud computer it
// also opens the page in the Cloud browser.

import { useBackend, useNow, useSessionView, useWorkspace } from "../../../app/hooks";
import { useStore } from "../../../lib/store";
import { EmptyState, Icon, IconButton, ScrollArea, Spinner, toast } from "../../primitives";
import type { SurfaceProps } from "../types";
import { useHostLinks } from "../cloud-screen/useHostLinks";
import { orderServers, serverAddress, serverDetail, serverKind } from "./logic";
import "./servers.css";

export default function ServersSurface({ context }: SurfaceProps) {
  if (context.kind !== "session") return null;
  return <ServerList chatId={context.chatId} />;
}

function ServerList({ chatId }: { chatId: string }) {
  const backend = useBackend();
  const view = useSessionView(chatId);
  const servers = useStore(backend.servers.watch(chatId));
  const device = view?.deviceName ?? "the session’s computer";
  const links = useHostLinks(chatId, view?.deviceId);
  const list = orderServers(servers.data ?? [], chatId);
  const byId = useWorkspace((ws) => ws.byId);
  const now = useNow();
  const titleOf = (id: string) => {
    const session = byId.get(id);
    return session && !session.untitled ? session.title : undefined;
  };

  const copy = (address: string) => {
    navigator.clipboard.writeText(address).then(
      () => toast("Address copied"),
      () => toast("Couldn’t copy the address. Your browser blocked the clipboard.", { tone: "danger" }),
    );
  };

  let body;
  if (list.length > 0) {
    body = (
      <ScrollArea className="rp-body" tabIndex={-1} role="region" aria-label="Servers">
        {servers.status === "error" && servers.error ? (
          <div className="rp-strip" role="alert">
            <span className="rp-strip-text">{servers.error.message}</span>
          </div>
        ) : null}
        <ul className="sv-list">
          {list.map((server) => {
            const address = serverAddress(server);
            return (
              <li key={server.id} className="sv-row">
                <Icon name="globe" size={15} className="sv-icon" />
                <span className="sv-text">
                  <span className="sv-head">
                    <span className="sv-address">{address}</span>
                    <span className="sv-kind">{serverKind(server)}</span>
                  </span>
                  <span className="sv-detail">{serverDetail(server, chatId, titleOf, now)}</span>
                </span>
                {links ? <IconButton icon="globe" size={24} label={`Open ${address} in the Cloud browser`} onClick={() => links.open(`http://${address}/`)} /> : null}
                <IconButton icon="copy" size={24} label={`Copy ${address}`} onClick={() => copy(address)} />
              </li>
            );
          })}
        </ul>
        <p className="rp-note">These run on {device}. {links ? "Open one in the Cloud browser, or copy its address." : "Open them in a browser there."}</p>
      </ScrollArea>
    );
  } else if (servers.status === "loading") {
    body = (
      <div className="rp-center" role="status">
        <Spinner label="Looking for dev servers…" />
        <span className="rp-center-label">Looking for dev servers…</span>
      </div>
    );
  } else if (servers.status === "error" && servers.error) {
    body = (
      <div className="rp-center" role="alert">
        <EmptyState compact title={servers.error.message} />
      </div>
    );
  } else if (servers.status === "idle") {
    body = (
      <div className="rp-center">
        <EmptyState compact title={`Can’t reach ${device}`} description="Servers are listed by the session’s computer. They show here when this browser can reach it." />
      </div>
    );
  } else {
    body = (
      <div className="rp-center">
        <EmptyState compact title="No dev servers running" description="Start a dev server in this project. It appears here within a few seconds." />
      </div>
    );
  }

  return <div className="rp-panel">{body}</div>;
}
