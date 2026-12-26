// The relay links the app holds, one per device, and the choice of home engine: the
// online computer used for account-wide calls (`Mutate`, Cloud, forwarding with
// `targetDeviceId`). docs/design/web-app.md §3.1.

import { RelayLink, type RelayLinkOptions, type RelayLinkStatus } from "./relay-link";

export type LinkFactoryOptions = Omit<RelayLinkOptions, "deviceId" | "onStatus" | "onDevices">;

export interface LinkPoolOptions extends LinkFactoryOptions {
  /** Any link's status changed. */
  onStatus?: (deviceId: string, status: RelayLinkStatus) => void;
  /** A link's `WatchDevices` canary delivered. */
  onDevices?: (deviceId: string, devices: unknown) => void;
}

export class LinkPool {
  private readonly links = new Map<string, RelayLink>();
  private disposed = false;

  constructor(private readonly options: LinkPoolOptions) {}

  /** The link for a device. Creating one dials nothing: a link connects when something uses it. */
  get(deviceId: string): RelayLink {
    let link = this.links.get(deviceId);
    if (!link) {
      const { onStatus, onDevices, ...rest } = this.options;
      link = new RelayLink({
        ...rest,
        deviceId,
        onStatus: (status) => {
          if (!this.disposed) onStatus?.(deviceId, status);
        },
        onDevices: (devices) => {
          if (!this.disposed) onDevices?.(deviceId, devices);
        },
      });
      this.links.set(deviceId, link);
    }
    return link;
  }

  peek(deviceId: string): RelayLink | undefined {
    return this.links.get(deviceId);
  }

  status(deviceId: string): RelayLinkStatus {
    return this.links.get(deviceId)?.status ?? "idle";
  }

  /** deviceId → status, for the devices the app has dialed. */
  statuses(): Map<string, RelayLinkStatus> {
    const out = new Map<string, RelayLinkStatus>();
    for (const [id, link] of this.links) if (link.status !== "idle") out.set(id, link.status);
    return out;
  }

  /** The network is back or the tab is visible: every link that is down looks again. */
  nudgeAll(): void {
    for (const link of this.links.values()) link.nudge();
  }

  dispose(): void {
    this.disposed = true;
    for (const link of this.links.values()) link.dispose();
    this.links.clear();
  }
}

// ───────────────────────────── home engine ─────────────────────────────

export interface HomeCandidate {
  deviceId: string;
  /** `online` by a fresh beat or a live link; `unknown` while presence has not settled. */
  presence: "online" | "unknown";
  /** Freshest beat or `lastSeenAt`, epoch ms. */
  lastSeenAt?: number;
}

export interface HomeChoiceInput {
  /** Computers that can be dialed over the relay and may be online. */
  candidates: readonly HomeCandidate[];
  /** The person's pick (`setHomeEngine`), if any. */
  pinned?: string | null;
  /** The home engine in use now. */
  current?: string | null;
  /** deviceId → until (epoch ms): dials that just failed. Skipped while others are left. */
  penalized?: ReadonlyMap<string, number>;
  now: number;
}

export interface HomeChoice {
  deviceId: string | null;
  /** Best first: online before unknown, then most recently seen, then id. */
  choices: string[];
  pinned: boolean;
}

/**
 * Pick the home engine. The person's pick wins while it is a candidate. Otherwise the
 * current one is kept while it is still a candidate and not failing (no flapping between
 * two healthy computers); otherwise the best candidate that is not failing; and when all
 * are failing, the one whose penalty ends first, so the app keeps trying.
 */
export function chooseHome(input: HomeChoiceInput): HomeChoice {
  const rank = (c: HomeCandidate) => (c.presence === "online" ? 0 : 1);
  const sorted = [...input.candidates].sort(
    (a, b) => rank(a) - rank(b) || (b.lastSeenAt ?? 0) - (a.lastSeenAt ?? 0) || (a.deviceId < b.deviceId ? -1 : a.deviceId > b.deviceId ? 1 : 0),
  );
  const choices = sorted.map((c) => c.deviceId);
  const failing = (id: string) => (input.penalized?.get(id) ?? 0) > input.now;
  if (input.pinned && choices.includes(input.pinned)) return { deviceId: input.pinned, choices, pinned: true };
  if (choices.length === 0) return { deviceId: null, choices, pinned: false };
  if (input.current && choices.includes(input.current) && !failing(input.current)) return { deviceId: input.current, choices, pinned: false };
  const healthy = choices.find((id) => !failing(id));
  if (healthy !== undefined) return { deviceId: healthy, choices, pinned: false };
  const soonest = [...choices].sort((a, b) => (input.penalized?.get(a) ?? 0) - (input.penalized?.get(b) ?? 0))[0] as string;
  return { deviceId: soonest, choices, pinned: false };
}
