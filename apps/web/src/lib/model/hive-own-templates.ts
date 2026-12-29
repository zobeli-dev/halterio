// Templates of the person's own (H18, docs/design/hive.md §4): a bug saved as something new
// bugs can start from: its name, what it is for and the rules it had then; no timer, no face
// and no memory. Synced in `preferences` rows `hive-template:<id>`, so every device offers
// them. Pure, and word for word with crates/proto/src/hive/own_templates.rs and
// templates.rs (`own_kickoff_prompt`).

import { KICKOFF_MARK } from "./hive";
import { oneLine } from "./hive-needs";
import { cleanPurpose } from "./hive-purpose";

/** Prefix of the `preferences` rows. */
export const OWN_TEMPLATE_PREFIX = "hive-template:";
/** How an own template's id starts, so it is never a built-in one's. */
export const OWN_ID_PREFIX = "my-";
export const OWN_NAME_CHARS = 60;
export const OWN_DESCRIPTION_CHARS = 120;
/** Rules and crew rules, together: how many, how long, how much. */
export const OWN_RULE_LINES = 40;
export const OWN_RULE_CHARS = 400;
export const OWN_RULE_BYTES = 10 * 1024;
export const MAX_OWN_TEMPLATES = 30;
export const OWN_TOO_LONG = "These rules are too long for a template: at most 40 lines and 10 KB. Shorten them first.";
export const OWN_NO_NAME = "Give the template a name.";
export const OWN_TOO_MANY = `You have ${MAX_OWN_TEMPLATES} templates. Remove one first.`;

export interface OwnTemplate {
  /** `my-` and lowercase letters, digits and `-`. */
  id: string;
  name: string;
  /** "" when it has none. */
  description: string;
  /** "" when it says none. */
  purpose: string;
  rules: string[];
  crew: string[];
  createdAt: number;
}

/** What the person saves: `createdAt` is the engine's to say. */
export type OwnTemplateInput = Omit<OwnTemplate, "createdAt">;

export const validOwnId = (id: string): boolean => id.length <= 64 && /^my-[a-z0-9-]+$/.test(id);

/** A new template's id. */
export const newOwnId = (): string => `${OWN_ID_PREFIX}${crypto.randomUUID()}`;

const cutLine = (text: string, max: number): string =>
  Array.from(oneLine(text))
    .slice(0, max)
    .join("")
    .replace(/\p{White_Space}+$/u, "");

/** The rules of a RULES.md or CREW.md, a line each without its list mark: no headings, no blanks (`rules_of`). */
export function rulesOf(file: string): string[] {
  return file
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line !== "" && !line.startsWith("#"))
    .map((line) => line.replace(/^[-*+•]+/u, "").trim())
    .filter((line) => line !== "");
}

function cleanRules(rules: readonly string[]): string[] | undefined {
  const clean: string[] = [];
  for (const raw of rules) {
    const rule = oneLine(raw);
    if (rule === "" || clean.includes(rule)) continue;
    if (Array.from(rule).length > OWN_RULE_CHARS) return undefined;
    clean.push(rule);
  }
  return clean;
}

/** Tidied as a row keeps it, or why it can't be kept (`validate`). Rules are never cut: half a rule is another rule. */
export function checkOwnTemplate<T extends OwnTemplateInput>(t: T): { template: T } | { problem: string } {
  if (!validOwnId(t.id)) return { problem: "Invalid template" };
  const name = cutLine(t.name, OWN_NAME_CHARS);
  if (name === "") return { problem: OWN_NO_NAME };
  const rules = cleanRules(t.rules);
  const crew = cleanRules(t.crew);
  if (!rules || !crew) return { problem: OWN_TOO_LONG };
  const all = [...rules, ...crew];
  const encoder = new TextEncoder();
  if (all.length > OWN_RULE_LINES || all.reduce((n, r) => n + encoder.encode(r).length, 0) > OWN_RULE_BYTES) return { problem: OWN_TOO_LONG };
  return { template: { ...t, name, description: cutLine(t.description, OWN_DESCRIPTION_CHARS), purpose: cleanPurpose(t.purpose) ?? "", rules, crew } };
}

/** A `hive-template:<id>` row's fields as a template; undefined for one that can't be kept. */
export function parseOwnTemplate(id: string, fields: Readonly<Record<string, unknown>>): OwnTemplate | undefined {
  const createdAt = typeof fields.createdAt === "string" ? Date.parse(fields.createdAt) : NaN;
  if (typeof fields.name !== "string" || !Number.isFinite(createdAt)) return undefined;
  const str = (v: unknown): string | undefined => (v === undefined || v === null ? "" : typeof v === "string" ? v : undefined);
  const list = (v: unknown): string[] | undefined => (v === undefined || v === null ? [] : Array.isArray(v) && v.every((x) => typeof x === "string") ? (v as string[]) : undefined);
  const [description, purpose, rules, crew] = [str(fields.description), str(fields.purpose), list(fields.rules), list(fields.crew)];
  if (description === undefined || purpose === undefined || !rules || !crew) return undefined;
  const checked = checkOwnTemplate<OwnTemplate>({ id, name: fields.name, description, purpose, rules, crew, createdAt });
  return "template" in checked ? checked.template : undefined;
}

/** The oldest first; the id breaks a tie. */
export const sortOwnTemplates = (list: readonly OwnTemplate[]): OwnTemplate[] => [...list].sort((a, b) => a.createdAt - b.createdAt || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));

/**
 * The first message a bug made from `t` gets (`own_kickoff_prompt`), word for word: a host
 * with a registry of its own never sees the template's row, so the message carries the rules.
 */
export function ownKickoff(name: string, t: Pick<OwnTemplate, "name" | "purpose" | "rules" | "crew">, purpose?: string): string {
  const said = cleanPurpose(purpose) ?? (t.purpose !== "" ? t.purpose : undefined);
  const lines = (ls: readonly string[]) => (ls.length === 0 ? "- (none yet)\n" : ls.map((l) => `- ${l}\n`).join(""));
  const ask =
    said !== undefined
      ? "who you are and what you are for, and that the person steers. Then ask one thing: what to start on first"
      : "who you are, and that the person steers. Then ask two things: what you are for (which project or area of work), and what to start on first";
  return (
    `${KICKOFF_MARK}, ${name}, a lead in the Hive, from the person’s “${t.name}” template. Nobody typed this.]\n\n` +
    (said !== undefined ? `You are for this: ${said}\n\n` : "") +
    "Halterio put your rules in RULES.md and your crew’s in CREW.md (the Halterio `hive_file` tool reads them). If either lacks any of these, save them there before anything else.\n" +
    `Your rules:\n${lines(t.rules)}` +
    `Your crew’s rules:\n${lines(t.crew)}\n` +
    `Say hello in two or three sentences: ${ask}. Start nothing yet, and don’t mention this message.`
  );
}
