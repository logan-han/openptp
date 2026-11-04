/**
 * Line drawing of a compact camera, front view. Quiet strokes in the text colours; the lens
 * glass picks up the accent and its iris turns while a camera is connecting.
 */
export function CameraIllustration({ state }: { state: "idle" | "found" | "connecting" }) {
  return (
    <svg
      className={`camera-illustration is-${state}`}
      width="184"
      height="116"
      viewBox="0 0 184 116"
      fill="none"
      aria-hidden="true"
    >
      {/* Top plate: mode dial, shutter release, power button. */}
      <rect className="ci-line" x="108" y="9" width="22" height="7" rx="2" />
      <rect className="ci-line" x="138" y="11" width="16" height="5" rx="2.5" />
      <rect className="ci-line" x="90" y="12" width="10" height="4" rx="2" />
      {/* Body. */}
      <rect className="ci-body" x="8" y="16" width="168" height="90" rx="13" />
      {/* Grip, with a few ridges. */}
      <path className="ci-line" d="M40 17 C30 36 30 86 40 105" />
      <path className="ci-faint" d="M20 34 V88 M26 30 V92 M32 28 V94" />
      {/* AF assist lamp and flash-like window. */}
      <circle className="ci-faint" cx="148" cy="31" r="3.5" />
      <rect className="ci-faint" x="54" y="27" width="16" height="6" rx="2" />
      {/* Lens: barrel, rings, glass, iris. */}
      <circle className="ci-line" cx="108" cy="64" r="33" />
      <circle className="ci-faint" cx="108" cy="64" r="27" />
      <circle className="ci-glass" cx="108" cy="64" r="20" />
      <g className="ci-iris">
        <path className="ci-blade" d="M108 50 L116 58 M122 64 L114 72 M108 78 L100 70 M94 64 L102 56" />
        <circle className="ci-pupil" cx="108" cy="64" r="7" />
      </g>
      <path className="ci-glint" d="M96 55 A15 15 0 0 1 104 49" />
    </svg>
  );
}
