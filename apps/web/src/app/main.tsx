import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "../styles/fonts.css";
import "../styles/tokens.css";
import "../styles/base.css";
import { App, chooseBackend } from "./App";
import { initAppearance } from "./appearance";
import { initTheme } from "./theme";
import { initViewport } from "./viewport";

initTheme();
initAppearance();
initViewport();

const root = document.getElementById("root");
if (!root) throw new Error("index.html has no #root");
const backend = await chooseBackend();
createRoot(root).render(
  <StrictMode>
    <App backend={backend} />
  </StrictMode>,
);
