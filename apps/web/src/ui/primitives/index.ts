// UI primitives, built to the desktop's anatomy (specs/theme-assets.md §3.7).
// Feature folders import from here, never from each other.
import "./primitives.css";

export { AgentMark, Icon, isIconName } from "./Icon";
export type { AgentMarkProps, IconName, IconProps } from "./Icon";
export { Button, IconButton } from "./Button";
export type { ButtonProps, IconButtonProps } from "./Button";
export { Menu, MenuButton, Popover } from "./Popover";
export type { MenuButtonProps, MenuItem, MenuProps, Placement, PopoverProps } from "./Popover";
export { Tooltip } from "./Tooltip";
export { Dialog } from "./Dialog";
export { ErrorBoundary } from "./ErrorBoundary";
export type { ErrorBoundaryProps } from "./ErrorBoundary";
export { ToastHost, toast, toastError } from "./Toast";
export { ScrollArea, focusHorizontalOverflow } from "./ScrollArea";
export { Resizer } from "./Resizer";
export { SegmentedControl, TextField } from "./Fields";
export type { SegmentedOption } from "./Fields";
export { Badge, EmptyState, Kbd, PanelGlyph, Pill, Spinner } from "./Feedback";
export { Wings } from "./Wings";
