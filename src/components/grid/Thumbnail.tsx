import { Aperture, File as FileIcon, Film, Image as ImageIcon } from "lucide-react";
import { memo, useEffect, useRef, useState } from "react";

import { thumbQueue, type ThumbTicket } from "../../lib/thumbQueue";

export type FormatKind = "photo" | "raw" | "video" | "other";

export function FormatIcon({ kind, size = 22 }: { kind: FormatKind; size?: number }) {
  switch (kind) {
    case "video":
      return <Film size={size} aria-hidden />;
    case "raw":
      return <Aperture size={size} aria-hidden />;
    case "photo":
      return <ImageIcon size={size} aria-hidden />;
    default:
      return <FileIcon size={size} aria-hidden />;
  }
}

type Phase = "waiting" | "loading" | "loaded" | "failed";

/**
 * A thumbnail that loads through the shared queue: nothing (the neutral well) while it
 * waits, the image once loaded, or a format icon when the camera has no thumbnail.
 */
export const Thumbnail = memo(function Thumbnail({
  url,
  priority,
  kind,
  label,
}: {
  url: string;
  priority: number;
  kind: FormatKind;
  /** Extension shown under the fallback icon, e.g. "MOV". */
  label: string;
}) {
  const initial: Phase = thumbQueue.isLoaded(url) ? "loaded" : thumbQueue.hasFailed(url) ? "failed" : "waiting";
  const [phase, setPhase] = useState<Phase>(initial);
  const ticket = useRef<ThumbTicket | null>(null);
  const priorityRef = useRef(priority);
  priorityRef.current = priority;

  useEffect(() => {
    if (thumbQueue.isLoaded(url)) {
      setPhase("loaded");
      return;
    }
    if (thumbQueue.hasFailed(url)) {
      setPhase("failed");
      return;
    }
    setPhase("waiting");
    const t = thumbQueue.request(priorityRef.current, () => setPhase((p) => (p === "waiting" ? "loading" : p)));
    ticket.current = t;
    return () => {
      t.release();
      if (ticket.current === t) ticket.current = null;
    };
  }, [url]);

  useEffect(() => {
    ticket.current?.setPriority(priority);
  }, [priority]);

  const finish = (ok: boolean) => {
    if (ok) thumbQueue.markLoaded(url);
    else thumbQueue.markFailed(url);
    ticket.current?.release();
    ticket.current = null;
    setPhase(ok ? "loaded" : "failed");
  };

  if (phase === "failed") {
    return (
      <span className="thumb-fallback" data-testid="thumb-fallback">
        <FormatIcon kind={kind} />
        <span>{label}</span>
      </span>
    );
  }
  if (phase === "waiting") return null;
  return (
    <img
      className={`thumb-img${phase === "loaded" ? " is-loaded" : ""}`}
      src={url}
      alt=""
      draggable={false}
      decoding="async"
      onLoad={() => finish(true)}
      onError={() => finish(false)}
    />
  );
});
