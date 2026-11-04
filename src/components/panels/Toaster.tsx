import { AlertCircle, CheckCircle2, Info, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { actions, useApp } from "../../store";
import type { Toast } from "../../store/types";
import { UpdatePrompt } from "./UpdatePrompt";

/**
 * Transient messages, bottom-centre. Hovering or focusing one pauses its timer. The update
 * prompt sits below them and stays until it is answered.
 */
export function Toaster() {
  const toasts = useApp((s) => s.toasts);
  const overViewer = useApp((s) => s.viewer !== null);
  return (
    <div
      className={`toaster${overViewer ? " over-viewer" : ""}`}
      aria-live="polite"
      aria-relevant="additions"
      data-testid="toaster"
    >
      <UpdatePrompt />
      {toasts.map((t) => (
        <ToastView key={t.id} toast={t} />
      ))}
    </div>
  );
}

function ToastView({ toast }: { toast: Toast }) {
  const [paused, setPaused] = useState(false);
  const remaining = useRef(toast.durationMs);
  const startedAt = useRef(0);

  useEffect(() => {
    if (paused) return;
    startedAt.current = performance.now();
    const timer = window.setTimeout(() => actions.dismissToast(toast.id), remaining.current);
    return () => {
      window.clearTimeout(timer);
      remaining.current = Math.max(800, remaining.current - (performance.now() - startedAt.current));
    };
  }, [paused, toast.id]);

  const Icon = toast.tone === "success" ? CheckCircle2 : toast.tone === "error" ? AlertCircle : Info;
  return (
    <div
      className={`toast tone-${toast.tone}`}
      role={toast.tone === "error" ? "alert" : "status"}
      data-testid="toast"
      onMouseEnter={() => setPaused(true)}
      onMouseLeave={() => setPaused(false)}
      onFocus={() => setPaused(true)}
      onBlur={() => setPaused(false)}
    >
      <Icon size={16} className="toast-icon" aria-hidden />
      <div className="toast-text">
        <span className="toast-message">{toast.message}</span>
        {toast.description ? <span className="toast-description">{toast.description}</span> : null}
      </div>
      {toast.action ? (
        <button
          type="button"
          className="btn btn-ghost toast-action"
          onClick={() => {
            toast.action?.run();
            actions.dismissToast(toast.id);
          }}
        >
          {toast.action.label}
        </button>
      ) : null}
      <button type="button" className="icon-btn toast-close" aria-label="Dismiss" onClick={() => actions.dismissToast(toast.id)}>
        <X size={14} />
      </button>
    </div>
  );
}
