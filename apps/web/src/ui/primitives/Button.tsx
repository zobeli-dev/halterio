import { forwardRef, type ButtonHTMLAttributes, type ReactNode } from "react";
import { Icon, type IconName } from "./Icon";
import { Tooltip } from "./Tooltip";

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  /** Primary uses the amber plate, ghost is text only, danger uses red, and subtle has a faint fill. */
  variant?: "primary" | "ghost" | "danger" | "subtle";
  size?: "md" | "sm";
  icon?: IconName;
  children?: ReactNode;
}

/** Padding 12 × 6, radius 8, 13px (popover.rs:1349-1397). */
export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = "ghost", size = "md", icon, className, children, type = "button", ...rest },
  ref,
) {
  return (
    <button ref={ref} type={type} className={`btn btn-${variant} btn-${size}${className ? ` ${className}` : ""}`} {...rest}>
      {icon ? <Icon name={icon} size={14} /> : null}
      {children}
    </button>
  );
});

export interface IconButtonProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "children"> {
  icon?: IconName;
  /** Required: the accessible name, also shown as the tooltip. */
  label: string;
  /** Box size in px: 28 (titlebar, footer), 24 (toolbars), 22 (code block actions). */
  size?: 28 | 24 | 22;
  iconSize?: number;
  /** A toggle that is on rests at wash(0.09). */
  pressed?: boolean;
  /** round = the composer's circular buttons. */
  shape?: "square" | "round";
  tooltip?: boolean;
  tooltipSide?: "top" | "bottom";
  children?: ReactNode;
}

/** A square icon button: radius 6, hover wash(0.11), glyph in muted text. */
export const IconButton = forwardRef<HTMLButtonElement, IconButtonProps>(function IconButton(
  { icon, label, size = 28, iconSize, pressed, shape = "square", tooltip = true, tooltipSide = "bottom", className, children, type = "button", ...rest },
  ref,
) {
  const button = (
    <button
      ref={ref}
      type={type}
      aria-label={label}
      aria-pressed={pressed}
      className={`icon-btn icon-btn-${shape}${className ? ` ${className}` : ""}`}
      style={{ width: size, height: size }}
      {...rest}
    >
      {children ?? (icon ? <Icon name={icon} size={iconSize ?? (size >= 28 ? 16 : 14)} /> : null)}
    </button>
  );
  return tooltip ? (
    <Tooltip label={label} side={tooltipSide}>
      {button}
    </Tooltip>
  ) : (
    button
  );
});
