import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import App from "./App";
import { applyTheme } from "./hooks/useTheme";
import { platform } from "./lib/platform";
import { startSelftestIfEnabled } from "./selftest";
import "./styles/tokens.css";
import "./styles/base.css";

// Before the first paint: platform tweaks (traffic-light inset) and the OS theme until the
// saved setting arrives, so nothing flashes.
document.documentElement.dataset.platform = platform;
applyTheme("system");

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);

// Only does anything when the app was started with GRAB_SELFTEST (see src/selftest.ts).
startSelftestIfEnabled();
