import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App.tsx";
import { configureKeybindsFromBridge } from "./lib/keybinds.ts";
import "./index.css";

// #1279: install user keybind overrides before the first keydown.
configureKeybindsFromBridge();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
