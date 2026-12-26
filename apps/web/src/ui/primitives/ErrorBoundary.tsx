// Keeps one broken piece from taking the page down. Content an agent wrote, or data from
// an engine, can be anything; when drawing it throws, this part shows a short note and the
// rest of the app keeps working. It tries again when `resetKey` changes.
//
// One failure is not a crash: a chunk that could not be fetched because the app was
// deployed after this page loaded (./stale-build.ts). The note then says so and offers
// Reload, which is the only thing that helps.

import { Component, type ErrorInfo, type ReactNode } from "react";
import { isChunkLoadError } from "./stale-build";

export interface ErrorBoundaryProps {
  children: ReactNode;
  /** What could not be shown, for the note: "this message", "the changes". */
  what?: string;
  /** Drawing is tried again when this changes (a new session, a new diff). */
  resetKey?: unknown;
  /** Smaller, inline note (inside a list). */
  compact?: boolean;
}

interface State {
  failed: boolean;
  /** The failure was a chunk this page could not fetch: the page is older than the server. */
  stale: boolean;
  key: unknown;
}

export class ErrorBoundary extends Component<ErrorBoundaryProps, State> {
  override state: State = { failed: false, stale: false, key: this.props.resetKey };

  static getDerivedStateFromError(error: unknown): Partial<State> {
    return { failed: true, stale: isChunkLoadError(error) };
  }

  static getDerivedStateFromProps(props: ErrorBoundaryProps, state: State): Partial<State> | null {
    return props.resetKey !== state.key ? { failed: false, stale: false, key: props.resetKey } : null;
  }

  override componentDidCatch(error: unknown, info: ErrorInfo): void {
    console.error(`Couldn’t show ${this.props.what ?? "this part"}`, error, info.componentStack);
  }

  override render(): ReactNode {
    if (!this.state.failed) return this.props.children;
    if (this.state.stale) {
      return (
        <div className={this.props.compact ? "error-boundary error-boundary-compact" : "error-boundary error-boundary-stale"} role="note">
          <span>Halterio was updated after you opened this page. Reload to show {this.props.what ?? "this part"}.</span>
          <button type="button" className="btn btn-primary btn-sm" onClick={() => window.location.reload()}>
            Reload
          </button>
        </div>
      );
    }
    return (
      <div className={this.props.compact ? "error-boundary error-boundary-compact" : "error-boundary"} role="note">
        Couldn’t show {this.props.what ?? "this part"}.
      </div>
    );
  }
}
