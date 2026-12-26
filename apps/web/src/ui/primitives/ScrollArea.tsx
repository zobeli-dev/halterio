import { forwardRef, type HTMLAttributes } from "react";

export interface ScrollAreaProps extends HTMLAttributes<HTMLDivElement> {
  /** Fade content out over a band at the bottom edge (the transcript's 24px band above the composer). */
  fadeBottom?: boolean | number;
  /** Same at the top edge. */
  fadeTop?: boolean | number;
}

/** A vertical scroller with the app's thin scrollbar and optional edge fades. */
export const ScrollArea = forwardRef<HTMLDivElement, ScrollAreaProps>(function ScrollArea(
  { fadeBottom, fadeTop, className, style, children, ...rest },
  ref,
) {
  const band = (v: boolean | number | undefined) => (v === true ? 24 : typeof v === "number" ? v : 0);
  return (
    <div
      ref={ref}
      className={`scroll-area${className ? ` ${className}` : ""}`}
      style={{ ...style, ["--fade-bottom" as string]: `${band(fadeBottom)}px`, ["--fade-top" as string]: `${band(fadeTop)}px` }}
      data-fade={fadeBottom || fadeTop ? "" : undefined}
      {...rest}
    >
      {children}
    </div>
  );
});
