import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { initI18n } from "./i18n";
import { applyTheme, prefsStore, watchSystemTheme } from "./lib/settings";
import "./styles/tokens.css";
import "./styles/app.css";

const initialPrefs = prefsStore.get();
initI18n(initialPrefs.lang);
applyTheme(initialPrefs.theme);
watchSystemTheme(() => prefsStore.get().theme);
document.documentElement.lang = initialPrefs.lang === "en" ? "en" : "zh-CN";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
