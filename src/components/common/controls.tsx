import { ChevronDown, ChevronRight } from "lucide-react";
import { useId, useState, type ReactNode } from "react";

export interface SegmentOption<T extends string | number> {
  value: T;
  label: ReactNode;
  /** Plain-text name when `label` isn't just text. */
  name?: string;
  count?: number;
  title?: string;
  disabled?: boolean;
  testId?: string;
}

/** A row of toggle buttons where exactly one is on (aria-pressed). */
export function Segmented<T extends string | number>({
  label,
  options,
  value,
  onChange,
  className,
}: {
  label: string;
  options: readonly SegmentOption<T>[];
  value: T;
  onChange(value: T): void;
  className?: string;
}) {
  return (
    <div className={`segmented${className ? ` ${className}` : ""}`} role="group" aria-label={label}>
      {options.map((o) => (
        <button
          key={String(o.value)}
          type="button"
          className="segment"
          aria-pressed={o.value === value}
          aria-label={o.name}
          title={o.title}
          disabled={o.disabled && o.value !== value}
          data-testid={o.testId}
          onClick={() => onChange(o.value)}
        >
          {o.label}
          {o.count !== undefined ? <span className="count">{o.count.toLocaleString("en-AU")}</span> : null}
        </button>
      ))}
    </div>
  );
}

/** Native <select> with a quiet look and a chevron. */
export function Select<T extends string>({
  value,
  onChange,
  options,
  label,
  id,
  className,
}: {
  value: T;
  onChange(value: T): void;
  options: readonly { value: T; label: string }[];
  /** Accessible name when there's no visible <label>. */
  label?: string;
  id?: string;
  className?: string;
}) {
  return (
    <span className={`select-wrap${className ? ` ${className}` : ""}`}>
      <select
        id={id}
        className="field-select"
        value={value}
        aria-label={label}
        onChange={(e) => onChange(e.target.value as T)}
      >
        {options.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
      <ChevronDown size={14} aria-hidden />
    </span>
  );
}

/** "Details" disclosure for the technical part of an error. */
export function TechnicalDetails({ detail, label = "Details" }: { detail: string; label?: string }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  return (
    <div className="tech-details">
      <button type="button" className="details-toggle" aria-expanded={open} aria-controls={id} onClick={() => setOpen((o) => !o)}>
        <ChevronRight size={14} aria-hidden />
        {label}
      </button>
      {open ? (
        <pre id={id} className="code-block tech-details-body">
          {detail}
        </pre>
      ) : null}
    </div>
  );
}
