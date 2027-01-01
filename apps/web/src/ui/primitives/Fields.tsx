import { forwardRef, useId, type InputHTMLAttributes, type KeyboardEvent, type ReactNode } from "react";
import { Icon, type IconName } from "./Icon";

export interface TextFieldProps extends Omit<InputHTMLAttributes<HTMLInputElement>, "size"> {
  label?: string;
  icon?: IconName;
  /** md: dialog field (padding 12 × 8, radius 8, 14px). sm: toolbar field (24px high, radius 6, 11.5px). */
  size?: "md" | "sm";
  /** Borderless, for a search row inside a popover. */
  bare?: boolean;
  trailing?: ReactNode;
}

export const TextField = forwardRef<HTMLInputElement, TextFieldProps>(function TextField(
  { label, icon, size = "md", bare, trailing, className, id, ...rest },
  ref,
) {
  const auto = useId();
  const inputId = id ?? auto;
  return (
    <div className={`field-wrap${className ? ` ${className}` : ""}`}>
      {label ? (
        <label htmlFor={inputId} className="field-label">
          {label}
        </label>
      ) : null}
      <div className={`field field-${size}${bare ? " field-bare" : ""}`}>
        {icon ? <Icon name={icon} size={14} className="field-icon" /> : null}
        <input ref={ref} id={inputId} className="field-input" autoComplete="off" spellCheck={false} {...rest} />
        {trailing}
      </div>
    </div>
  );
});

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
  icon?: IconName;
}

export interface SegmentedControlProps<T extends string> {
  options: readonly SegmentedOption<T>[];
  value: T;
  onChange: (value: T) => void;
  label: string;
}

/** A row of mutually exclusive choices; arrow keys move the selection. */
export function SegmentedControl<T extends string>({ options, value, onChange, label }: SegmentedControlProps<T>) {
  const onKeyDown = (e: KeyboardEvent) => {
    const at = options.findIndex((o) => o.value === value);
    const delta = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (delta === 0) return;
    e.preventDefault();
    const index = (at + delta + options.length) % options.length;
    const next = options[index];
    if (next) {
      e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="radio"]')[index]?.focus();
      onChange(next.value);
    }
  };
  return (
    <div role="radiogroup" aria-label={label} className="segmented" onKeyDown={onKeyDown}>
      {options.map((o) => (
        <button
          key={o.value}
          type="button"
          role="radio"
          aria-checked={o.value === value}
          tabIndex={o.value === value ? 0 : -1}
          className="segmented-option"
          onClick={() => onChange(o.value)}
        >
          {o.icon ? <Icon name={o.icon} size={14} /> : null}
          {o.label}
        </button>
      ))}
    </div>
  );
}
