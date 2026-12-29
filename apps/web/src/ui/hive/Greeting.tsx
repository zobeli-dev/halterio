// A bug's face and name where its transcript will be (shell/hive.rs `render_hive_greeting`):
// before any message, and while its first turn (the kickoff Halterio sent it, which the
// transcript hides) hasn't said anything yet: "Setting up <name>…".

import { Wings } from "../primitives";
import type { Species } from "../../lib/model/hive";
import { FacePlate } from "./Face";
import "./hive.css";

export function HiveGreeting({ species, hue, name, settingUp, conversation = false }: { species: Species; hue?: number | undefined; name: string; settingUp: boolean; conversation?: boolean }) {
  // H13: a new conversation with the bug (threads.rs `render_thread_greeting`).
  if (conversation) {
    return (
      <div className="hive-greeting" data-nocopy="">
        <FacePlate species={species} hue={hue} side={112} pitch={9} />
        <div className="hive-greeting-name">{name}, in a new conversation</div>
        <div className="hive-greeting-line">It keeps the same rules and notes as {name}.</div>
      </div>
    );
  }
  return (
    <div className="hive-greeting" data-nocopy="">
      <FacePlate species={species} hue={hue} side={112} pitch={9} />
      <div className="hive-greeting-name">{name}</div>
      {settingUp ? (
        <div className="hive-greeting-line" role="status">
          <Wings size="square" />
          <span>Setting up {name}…</span>
        </div>
      ) : (
        <div className="hive-greeting-line">Tell it what it’s for. The sessions it starts become its crew.</div>
      )}
    </div>
  );
}
