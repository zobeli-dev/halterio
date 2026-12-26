// The frame every settings section sits in: the list of sections beside one section's
// rows. A new section adds an entry to SECTIONS (and a route) and renders inside
// <SettingsLayout section="…">.

import type { ReactNode } from "react";
import { Link, type Route } from "../../app/router";
import { Icon, ScrollArea, type IconName } from "../primitives";
import "./settings.css";

export type SettingsSection = Extract<Route, { name: "settings" }>["section"];

export const SECTIONS: readonly { id: SettingsSection; label: string; icon: IconName }[] = [
  { id: "account", label: "Account", icon: "halterio-logo" },
  { id: "appearance", label: "Appearance", icon: "sun" },
  { id: "notifications", label: "Notifications", icon: "bell" },
  { id: "integrations", label: "Integrations", icon: "bot" },
];

export function SettingsLayout({ section, title, lede, children }: { section: SettingsSection; title: string; lede?: string; children: ReactNode }) {
  return (
    <ScrollArea className="page">
      <div className="st-frame">
        <nav className="st-nav" aria-label="Settings">
          <div className="st-nav-title">Settings</div>
          <ul>
            {SECTIONS.map((s) => (
              <li key={s.id}>
                <Link to={{ name: "settings", section: s.id }} className="st-nav-item" aria-current={s.id === section ? "page" : undefined}>
                  <Icon name={s.icon} size={15} />
                  <span className="truncate">{s.label}</span>
                </Link>
              </li>
            ))}
          </ul>
        </nav>
        <div className="st-column">
          <h1 className="page-title">{title}</h1>
          {lede ? <p className="page-lede">{lede}</p> : null}
          {children}
        </div>
      </div>
    </ScrollArea>
  );
}

/** A group of rows under an optional heading. */
export function SettingsGroup({ title, children }: { title?: string; children: ReactNode }) {
  return (
    <section className="page-section">
      {title ? <h2 className="page-section-title">{title}</h2> : null}
      <div className="card">{children}</div>
    </section>
  );
}

/** One setting: its name and what it does on the left, its control on the right. */
export function SettingsRow({ title, description, children, stacked }: { title: string; description?: ReactNode; children: ReactNode; stacked?: boolean }) {
  return (
    <div className={`card-row st-row${stacked ? " st-row-stacked" : ""}`}>
      <div className="card-row-text">
        <div className="card-row-title">{title}</div>
        {description ? <div className="card-row-desc">{description}</div> : null}
      </div>
      <div className="st-control">{children}</div>
    </div>
  );
}
