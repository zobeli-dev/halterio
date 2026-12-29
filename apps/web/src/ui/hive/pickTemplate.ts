// What a new bug can start from (H7, H18): the person's own templates, then Halterio's nine;
// and what picking one does to the fields. Pure.

import { BUG_TEMPLATES, purposeAfterPick, timerPhrase, type BugTemplate } from "../../lib/model/hive-templates";
import type { OwnTemplate } from "../../lib/model/hive-own-templates";
import { MAX_BUG_NAME } from "../../lib/model/hive";
import { singleLine } from "../../lib/model/view";

export interface TemplateChoice {
  id: string;
  name: string;
  /** Its one line. */
  line: string;
  purpose: string;
  rules: readonly string[];
  crew: readonly string[];
  /** What a bug made from it would tell you. The person's own have none. */
  example?: string;
  /** "It proposes a timer, weekdays at 9:00, which waits for your approval and starts paused." */
  timers: string[];
  own: boolean;
}

/** How many show before "5 more". */
export const TEMPLATES_SHOWN = 5;

const builtIn = (t: BugTemplate, tz: string): TemplateChoice => ({
  id: t.id,
  name: t.name,
  line: t.description,
  purpose: t.purpose,
  rules: t.rules,
  crew: t.crew,
  example: t.example,
  timers: t.timers.map((timer) => `It proposes a timer, ${timerPhrase(timer)}${tz === "UTC" ? " UTC" : ""}, which waits for your approval and starts paused.`),
  own: false,
});

/** The person's own first. */
export const templateChoices = (own: readonly OwnTemplate[], tz: string): TemplateChoice[] => [
  ...own.map((t): TemplateChoice => ({ id: t.id, name: t.name, line: t.description !== "" ? t.description : t.purpose !== "" ? t.purpose : "Your template", purpose: t.purpose, rules: t.rules, crew: t.crew, timers: [], own: true })),
  ...BUG_TEMPLATES.map((t) => builtIn(t, tz)),
];

/** The ones in view: the first few, and the picked one wherever it is. */
export function choicesShown(all: readonly TemplateChoice[], picked: string | undefined, open: boolean): TemplateChoice[] {
  return open || all.length <= TEMPLATES_SHOWN ? [...all] : all.filter((t, ix) => ix < TEMPLATES_SHOWN || t.id === picked);
}

/** What the person gave, by hand or not: a field the template filled is Halterio's to change, a typed one never is. */
export interface Fields {
  name: string;
  purpose: string;
}
export function fieldsAfterPick(fields: Fields, last: TemplateChoice | undefined, next: TemplateChoice | undefined): Fields {
  const name = singleLine(fields.name);
  const ours = name === "" || (last !== undefined && last.name === name);
  return { name: ours ? (next?.name ?? "").slice(0, MAX_BUG_NAME) : fields.name, purpose: purposeAfterPick(fields.purpose, last, next) };
}
