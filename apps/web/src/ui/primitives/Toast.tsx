import { useStore } from "../../lib/store";
import { Button } from "./Button";
import { toasts } from "./toast-store";

export { toast, toastError, type ToastSpec } from "./toast-store";

/** Mount once, in the shell. */
export function ToastHost() {
  const list = useStore(toasts);
  return (
    <div className="toast-host" role="status" aria-live="polite">
      {list.map((t) => (
        <div key={t.id} className={`toast frost-popover toast-${t.tone}`}>
          <span className="toast-message">{t.message}</span>
          {t.action ? (
            <Button
              size="sm"
              variant="subtle"
              onClick={() => {
                t.action?.run();
                toasts.update((all) => all.filter((x) => x.id !== t.id));
              }}
            >
              {t.action.label}
            </Button>
          ) : null}
        </div>
      ))}
    </div>
  );
}
