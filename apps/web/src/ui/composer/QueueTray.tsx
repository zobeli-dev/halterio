// The queue tray above the pill: messages waiting for the agent, in send order. Rows
// reorder by dragging the handle or with the arrow keys on it, edit in place, and offer
// the one primary action the desktop does (crates/ui/src/queue.rs).

import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import type { SessionHandle } from "../../lib/backend/backend";
import type { QueuedMessage } from "../../lib/model/types";
import { preview as handoffPreview } from "../../lib/model/hive-handoff";
import { attachedPlaceholder, singleLine } from "../../lib/model/view";
import { Button, Icon, IconButton, Tooltip, toastError } from "../primitives";
import { dropIndex, enterAction, moveItem, queuePrimary } from "./logic";

const ROW_SLOT = 36; // 32px row + 4px gap

export interface QueueTrayProps {
  items: readonly QueuedMessage[];
  handle: SessionHandle;
  canSteer: boolean;
}

export function QueueTray({ items, handle, canSteer }: QueueTrayProps) {
  // The order shown: the store's, or a local move the host has not echoed yet.
  const [local, setLocal] = useState<readonly QueuedMessage[] | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [drag, setDrag] = useState<{ id: string; from: number; to: number; dy: number } | null>(null);
  const [announcement, setAnnouncement] = useState("");
  const list = useRef<HTMLUListElement>(null);
  const dragStart = useRef(0);
  useEffect(() => setLocal(null), [items]);
  const shown = local ?? items;

  const move = (id: string, to: number) => {
    const from = shown.findIndex((i) => i.id === id);
    const next = moveItem(shown, from, to);
    if (next === shown) return;
    setLocal(next);
    setAnnouncement(`Moved to position ${next.findIndex((i) => i.id === id) + 1} of ${next.length}.`);
    handle.moveQueued(id, next.findIndex((i) => i.id === id)).catch((e: unknown) => {
      setLocal(null);
      toastError(e);
    });
  };

  const onHandleKey = (e: KeyboardEvent, id: string, index: number) => {
    if (e.key === "ArrowUp") move(id, index - 1);
    else if (e.key === "ArrowDown") move(id, index + 1);
    else if (e.key === "Home") move(id, 0);
    else if (e.key === "End") move(id, shown.length - 1);
    else return;
    e.preventDefault();
  };
  const onHandleDown = (e: PointerEvent<HTMLButtonElement>, id: string, index: number) => {
    if (e.button !== 0 || shown.length < 2) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    dragStart.current = e.clientY;
    setDrag({ id, from: index, to: index, dy: 0 });
  };
  const onHandleMove = (e: PointerEvent<HTMLButtonElement>) => {
    if (!drag || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
    const top = list.current?.getBoundingClientRect().top ?? 0;
    const tops = shown.map((_, i) => i * ROW_SLOT);
    const dy = e.clientY - dragStart.current;
    setDrag({ ...drag, dy, to: dropIndex(e.clientY - top - 4, tops, 32) });
  };
  const onHandleUp = () => {
    if (!drag) return;
    const { id, from, to } = drag;
    setDrag(null);
    if (to !== from) move(id, to);
  };

  // While a row is dragged the others slide out of its way.
  const offset = (index: number): number => {
    if (!drag) return 0;
    if (index === drag.from) return Math.max(-drag.from * ROW_SLOT, Math.min((shown.length - 1 - drag.from) * ROW_SLOT, drag.dy));
    if (drag.to > drag.from && index > drag.from && index <= drag.to) return -ROW_SLOT;
    if (drag.to < drag.from && index >= drag.to && index < drag.from) return ROW_SLOT;
    return 0;
  };

  return (
    <div className="cmp-tray cmp-queue">
      <ul ref={list} className="cmp-queue-list" aria-label="Queued messages">
        {shown.map((item, i) => {
          const attachments = item.attachments?.length ?? 0;
          const gated = item.deliveryGate !== undefined;
          const primary = queuePrimary({ hasAttachments: attachments > 0, canSteer, gated });
          if (editing === item.id) {
            return (
              <li key={item.id} className="cmp-queue-row cmp-queue-editing">
                <QueueEditor
                  item={item}
                  onCancel={() => setEditing(null)}
                  onSave={(text) =>
                    handle.updateQueued(item.id, text).then(
                      () => setEditing(null),
                      (e: unknown) => toastError(e),
                    )
                  }
                />
              </li>
            );
          }
          return (
            <li
              key={item.id}
              className="cmp-queue-row"
              data-dragging={drag?.id === item.id || undefined}
              data-sliding={drag && drag.id !== item.id ? "" : undefined}
              style={drag ? { transform: `translateY(${offset(i)}px)` } : undefined}
            >
              <button
                type="button"
                className="cmp-queue-handle"
                aria-label={`Reorder message ${i + 1} of ${shown.length}. Use the arrow keys.`}
                aria-roledescription="sortable"
                disabled={shown.length < 2}
                onKeyDown={(e) => onHandleKey(e, item.id, i)}
                onPointerDown={(e) => onHandleDown(e, item.id, i)}
                onPointerMove={onHandleMove}
                onPointerUp={onHandleUp}
                onPointerCancel={() => setDrag(null)}
              >
                <Icon name="queue-drag-handle" size={13} />
              </button>
              <span className="cmp-queue-text truncate" title={item.text}>
                {handoffPreview(item.text) ?? (singleLine(item.text) || (attachments > 0 ? attachedPlaceholder(item.attachments ?? []) : ""))}
              </span>
              {attachments > 0 ? (
                <span className="cmp-queue-meta" aria-label={`${attachments} attached`}>
                  <Icon name="queue-paperclip" size={13} />
                  {attachments}
                </span>
              ) : null}
              {item.deliveryGate?.kind === "editing" ? <span className="cmp-queue-meta">Being edited</span> : null}
              {item.deliveryGate?.kind === "reviewRequired" ? <span className="cmp-queue-meta cmp-queue-warn">Edit to send</span> : null}
              <span className="cmp-queue-actions">
                {primary ? (
                  <Tooltip label={primary.tooltip} side="top">
                    <button
                      type="button"
                      className="cmp-queue-action"
                      onClick={() => (primary.kind === "sendNow" ? handle.sendQueuedNow(item.id) : handle.steerQueuedNow(item.id)).catch(toastError)}
                    >
                      {primary.label}
                    </button>
                  </Tooltip>
                ) : null}
                {primary && primary.kind !== "sendNow" ? (
                  <IconButton icon="queue-send" label="Send now (interrupt)" size={24} iconSize={13} tooltipSide="top" onClick={() => handle.sendQueuedNow(item.id).catch(toastError)} />
                ) : null}
                <IconButton icon="pen" label="Edit" size={24} iconSize={13} tooltipSide="top" disabled={item.deliveryGate?.kind === "editing"} onClick={() => setEditing(item.id)} />
                <IconButton icon="queue-close" label="Remove" size={24} iconSize={13} tooltipSide="top" onClick={() => handle.removeQueued(item.id).catch(toastError)} />
              </span>
            </li>
          );
        })}
      </ul>
      <span className="visually-hidden" role="status" aria-live="polite">
        {announcement}
      </span>
    </div>
  );
}

function QueueEditor({ item, onSave, onCancel }: { item: QueuedMessage; onSave: (text: string) => Promise<void>; onCancel: () => void }) {
  const [text, setText] = useState(item.text);
  const [saving, setSaving] = useState(false);
  const area = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    const el = area.current;
    el?.focus();
    el?.setSelectionRange(el.value.length, el.value.length);
  }, []);
  useEffect(() => {
    const el = area.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(160, el.scrollHeight)}px`;
  }, [text]);
  const save = () => {
    if (saving || text.trim() === "") return;
    setSaving(true);
    onSave(text.trim()).finally(() => setSaving(false));
  };
  return (
    <>
      <textarea
        ref={area}
        className="cmp-queue-input"
        rows={1}
        value={text}
        aria-label="Edit queued message"
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            onCancel();
          } else if (enterAction({ key: e.key, shiftKey: e.shiftKey, altKey: e.altKey, isComposing: e.nativeEvent.isComposing, keyCode: e.nativeEvent.keyCode }) === "send") {
            e.preventDefault();
            save();
          }
        }}
      />
      <span className="cmp-queue-edit-actions">
        <Button size="sm" onClick={onCancel}>
          Cancel
        </Button>
        <Button size="sm" variant="subtle" disabled={saving || text.trim() === ""} onClick={save}>
          Save to queue
        </Button>
      </span>
    </>
  );
}
