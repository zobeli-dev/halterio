// Settings → Appearance: theme, density, conversation width and how sessions are
// organized. Every choice is kept in this browser only.
//
// Not here: fonts, custom themes, wallpapers, motion (the page follows the system's
// reduced-motion setting).

import { useEffect, useId } from "react";
import { resolveTheme, setSimpleInterface, setTheme, useSimpleInterface, useTheme, type ThemeChoice } from "../../app/hooks";
import type { SidebarOrganize } from "../../lib/model/view";
import { Button, SegmentedControl, type SegmentedOption } from "../primitives";
import { setAppearance, useAppearance, WIDTH, type Density } from "./appearance";
import { SettingsGroup, SettingsLayout, SettingsRow } from "./SettingsLayout";

const THEMES: SegmentedOption<ThemeChoice>[] = [
  { value: "dark", label: "Dark", icon: "moon" },
  { value: "light", label: "Light", icon: "sun" },
  { value: "system", label: "System", icon: "monitor" },
];

const INTERFACES: SegmentedOption<"full" | "simple">[] = [
  { value: "full", label: "Full" },
  { value: "simple", label: "Simpler" },
];

const DENSITIES: SegmentedOption<Density>[] = [
  { value: "comfortable", label: "Comfortable" },
  { value: "compact", label: "Compact" },
];

/** The sidebar's own labels for the same choice. */
const ORGANIZE: SegmentedOption<SidebarOrganize>[] = [
  { value: "attention", label: "By attention" },
  { value: "device", label: "By device" },
  { value: "project", label: "By project" },
  { value: "list", label: "None" },
];

const ORGANIZE_NOTE: Record<SidebarOrganize, string> = {
  attention: "Sessions that need you come first, then running ones, then the rest.",
  device: "Sessions are grouped under the computer they run on.",
  project: "Sessions are grouped under their project.",
  list: "One list, newest first.",
};

export function AppearanceSettings() {
  const theme = useTheme();
  const appearance = useAppearance();
  const widthId = useId();
  const width = appearance.transcriptWidth;
  const simple = useSimpleInterface();

  return (
    <SettingsLayout section="appearance" title="Appearance" lede="How Halterio looks in this browser. These choices aren’t shared with your other devices.">
      <SettingsGroup>
        <SettingsRow title="Theme" description={theme === "system" ? `Follows your system: Halterio ${resolveTheme(theme) === "light" ? "Light" : "Dark"} right now.` : `Halterio ${theme === "light" ? "Light" : "Dark"}.`}>
          <SegmentedControl label="Theme" options={THEMES} value={theme} onChange={setTheme} />
        </SettingsRow>
        <SettingsRow
          title="Interface"
          description={simple ? "Side chats have one header, and the context ring shows once the window is filling up." : "Every header, toolbar and gauge shows."}
        >
          <SegmentedControl label="Interface" options={INTERFACES} value={simple ? "simple" : "full"} onChange={(choice) => setSimpleInterface(choice === "simple")} />
        </SettingsRow>
        <SettingsRow title="Density" description={appearance.density === "compact" ? "Sessions in the sidebar take one line each." : "Sessions in the sidebar show their project and branch."}>
          <SegmentedControl label="Density" options={DENSITIES} value={appearance.density} onChange={(density) => setAppearance({ density })} />
        </SettingsRow>
      </SettingsGroup>

      <SettingsGroup title="Conversation">
        <SettingsRow title="Conversation width" description="Maximum width for messages and the composer." stacked>
          <div className="st-width">
            <input
              id={widthId}
              className="st-range"
              type="range"
              min={WIDTH.min}
              max={WIDTH.max}
              step={WIDTH.step}
              value={width}
              aria-label="Conversation width"
              aria-valuetext={`${width} pixels`}
              style={{ ["--fill" as string]: `${((width - WIDTH.min) / (WIDTH.max - WIDTH.min)) * 100}%` }}
              onChange={(e) => setAppearance({ transcriptWidth: Number(e.target.value) })}
            />
            <output className="st-width-value" htmlFor={widthId}>
              {width} px
            </output>
            <Button size="sm" variant="subtle" disabled={width === WIDTH.default} onClick={() => setAppearance({ transcriptWidth: WIDTH.default })}>
              Reset
            </Button>
          </div>
          <div className="st-preview" aria-hidden="true">
            <div className="st-preview-sidebar" data-density={appearance.density}>
              <span />
              <span />
              <span />
              <span />
            </div>
            <div className="st-preview-main">
              <div className="st-preview-column" style={{ width: `${(width / WIDTH.max) * 100}%` }}>
                <span className="st-preview-bubble" />
                <span className="st-preview-line" />
                <span className="st-preview-line" />
                <span className="st-preview-line st-preview-line-short" />
                <span className="st-preview-pill" />
              </div>
            </div>
          </div>
        </SettingsRow>
      </SettingsGroup>

      <SettingsGroup title="Sidebar">
        <SettingsRow title="Organize sessions" description={ORGANIZE_NOTE[appearance.organize]} stacked>
          <SegmentedControl label="Organize sessions" options={ORGANIZE} value={appearance.organize} onChange={(organize) => setAppearance({ organize })} />
        </SettingsRow>
      </SettingsGroup>

      <section className="page-section">
        <h2 className="page-section-title">Credits</h2>
        <p className="st-credits">
          Icons: IBM Carbon, Apache License 2.0 (<a href="/licenses/Carbon-Apache-2.0.txt">licence</a>). Fonts: Hanken Grotesk (<a href="/licenses/HankenGrotesk-OFL.txt">licence</a>) and JetBrains Mono (<a href="/licenses/JetBrainsMono-OFL.txt">licence</a>), SIL Open Font License 1.1.
        </p>
      </section>
    </SettingsLayout>
  );
}
