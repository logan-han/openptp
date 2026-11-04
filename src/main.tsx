import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

// Tokens and the shared primitives load before any component, so component rules win ties
// with them (a .toast-action is still a .btn, but keeps its own colour).
import "./styles/tokens.css";
import "./styles/base.css";
import App from "./App";
import { applyTheme } from "./hooks/useTheme";
import { platform } from "./lib/platform";
import { startSelftestIfEnabled } from "./selftest";

// Before the first paint: platform tweaks (traffic-light inset) and the OS theme until the
// saved setting arrives, so nothing flashes.
document.documentElement.dataset.platform = platform;
applyTheme("system");

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);

// Only does anything when the app was started with OPENPTP_SELFTEST (see src/selftest.ts).
startSelftestIfEnabled();
