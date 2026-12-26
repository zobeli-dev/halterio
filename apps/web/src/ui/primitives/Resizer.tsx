import { useRef, type KeyboardEvent, type PointerEvent } from "react";

export interface ResizerProps {
  /** Which panel edge the handle sits on: `right` grows the panel when dragged right. */
  edge: "left" | "right";
  value: number;
  min: number;
  max: number;
  onChange: (value: number) => void;
  /** Double-click or Enter resets to this. */
  defaultValue?: number;
  label: string;
}

/** A 1px hairline with a wide invisible grab area; drag, arrow keys (16px steps) or double-click. */
export function Resizer({ edge, value, min, max, onChange, defaultValue, label }: ResizerProps) {
  const drag = useRef<{ x: number; start: number } | null>(null);
  const clamp = (v: number) => Math.round(Math.min(max, Math.max(min, v)));
  const sign = edge === "right" ? 1 : -1;

  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { x: e.clientX, start: value };
    document.body.classList.add("is-resizing");
  };
  const onPointerMove = (e: PointerEvent<HTMLDivElement>) => {
    if (!drag.current) return;
    onChange(clamp(drag.current.start + sign * (e.clientX - drag.current.x)));
  };
  const end = () => {
    drag.current = null;
    document.body.classList.remove("is-resizing");
  };
  const onKeyDown = (e: KeyboardEvent) => {
    const step = e.shiftKey ? 64 : 16;
    if (e.key === "ArrowLeft") onChange(clamp(value - sign * step));
    else if (e.key === "ArrowRight") onChange(clamp(value + sign * step));
    else if (e.key === "Enter" && defaultValue !== undefined) onChange(clamp(defaultValue));
    else return;
    e.preventDefault();
  };
  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label={label}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={value}
      tabIndex={0}
      className={`resizer resizer-${edge}`}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={end}
      onPointerCancel={end}
      onDoubleClick={() => defaultValue !== undefined && onChange(clamp(defaultValue))}
      onKeyDown={onKeyDown}
    />
  );
}
