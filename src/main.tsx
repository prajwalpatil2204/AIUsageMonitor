import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import "./styles.css";

// The desktop shell renders either the dashboard or the taskbar overlay panel,
// selected by the URL hash (#/overlay). No router dependency is needed for two
// routes, which keeps the bundle small and startup fast.

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
