import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { BackendProvider } from "./context/BackendProvider";
import { ThemeProvider } from "./context/ThemeProvider";

const root = document.getElementById("root");
if (!root) throw new Error("Missing application root");

createRoot(root).render(
  <StrictMode>
    <ThemeProvider>
      <BackendProvider>
        <App />
      </BackendProvider>
    </ThemeProvider>
  </StrictMode>,
);
