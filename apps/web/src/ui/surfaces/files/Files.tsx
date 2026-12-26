// The Files surface (WA11): the explorer tab, or one file's tab. index.ts registers it.

import { useCallback, useMemo } from "react";
import type { FilesTarget } from "../../../lib/backend/apis/files";
import { Spinner } from "../../primitives";
import type { SurfaceProps } from "../types";
import { Explorer } from "./Explorer";
import { FileView } from "./FileView";
import type { FileParams } from "./paths";
import "./files.css";

export default function Files({ context, params, tab, setParams }: SurfaceProps<FileParams>) {
  const chatId = context.kind === "session" ? context.chatId : undefined;
  const deviceId = context.deviceId;
  const target = useMemo<FilesTarget | undefined>(() => (chatId !== undefined && deviceId !== undefined ? { chatId, deviceId } : undefined), [chatId, deviceId]);
  const cwd = context.kind === "session" ? context.session?.chat.cwd : undefined;
  const onRevealed = useCallback(() => setParams({ reveal: undefined }), [setParams]);
  const setShowAll = useCallback((on: boolean) => setParams({ all: on ? true : undefined }), [setParams]);

  if (!target) {
    return (
      <div className="rp-panel fx">
        <div className="rp-center">
          <Spinner size={16} label="Loading" />
        </div>
      </div>
    );
  }
  return (
    <div className="rp-panel fx">
      {params.path === undefined ? (
        <Explorer
          target={target}
          paneKey={context.key}
          tabKey={tab.key}
          showAll={params.all === true}
          setShowAll={setShowAll}
          reveal={params.reveal}
          onRevealed={onRevealed}
          active={tab.active}
          cwd={cwd}
        />
      ) : (
        <FileView key={params.path} target={target} paneKey={context.key} path={params.path} line={params.line} cwd={cwd} active={tab.active} />
      )}
    </div>
  );
}
