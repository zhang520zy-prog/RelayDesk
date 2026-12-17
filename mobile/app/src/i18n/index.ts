import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import { zh } from "./zh";
import { en } from "./en";
import type { LangChoice } from "@/lib/settings";

export function resolveLanguage(choice: LangChoice): "zh" | "en" {
  if (choice !== "system") return choice;
  const nav = navigator.language.toLowerCase();
  return nav.startsWith("zh") ? "zh" : "en";
}

export function initI18n(choice: LangChoice): typeof i18n {
  void i18n.use(initReactI18next).init({
    resources: { zh, en },
    lng: resolveLanguage(choice),
    fallbackLng: "en",
    interpolation: { escapeValue: false },
    returnEmptyString: false,
  });
  return i18n;
}

export function setLanguage(choice: LangChoice): void {
  void i18n.changeLanguage(resolveLanguage(choice));
  document.documentElement.lang = resolveLanguage(choice) === "zh" ? "zh-CN" : "en";
}

export default i18n;
