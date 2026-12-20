import { computed, ref } from "vue";
import { en } from "./en";
import { es } from "./es";
import { ptBR } from "./pt-BR";

export type Locale = "pt-BR" | "en" | "es";
export type MessageKey = keyof typeof ptBR;
export type Messages = { [K in MessageKey]: string };

const catalogs: Record<Locale, Messages> = {
  "pt-BR": ptBR,
  en,
  es,
};

const UI_LOCALES: Locale[] = ["pt-BR", "en", "es"];

export const languagePreference = ref("auto");

export function resolveLocale(preference: string, navigatorLanguage = navigator.language): Locale {
  if (preference && preference !== "auto") {
    const exact = UI_LOCALES.find((item) => item.toLowerCase() === preference.toLowerCase());
    if (exact) return exact;
    const prefix = preference.split(/[-_]/)[0]?.toLowerCase();
    if (prefix === "pt") return "pt-BR";
    if (prefix === "es") return "es";
    if (prefix === "en") return "en";
  }
  const nav = (navigatorLanguage || "en").toLowerCase();
  if (nav.startsWith("pt")) return "pt-BR";
  if (nav.startsWith("es")) return "es";
  return "en";
}

export const locale = computed(() => resolveLocale(languagePreference.value));

export function setLanguagePreference(value: string) {
  languagePreference.value = value || "auto";
}

export function t(key: MessageKey | string, vars?: Record<string, string | number>): string {
  const active = catalogs[locale.value];
  const fallbackEn = catalogs.en;
  const fallbackPt = catalogs["pt-BR"];
  let text =
    active[key as MessageKey] ??
    fallbackEn[key as MessageKey] ??
    fallbackPt[key as MessageKey] ??
    key;
  if (vars) {
    for (const [name, value] of Object.entries(vars)) {
      text = text.replaceAll(`{${name}}`, String(value));
    }
  }
  return text;
}

export function translateCode(code: string | null | undefined, vars?: Record<string, string | number>): string {
  if (!code) return "";
  // `prepare_failed:<exit code>`
  const [prefix, exit] = code.split(":", 2);
  if (prefix === "prepare_failed" && exit !== undefined) return t("status.prepare_failed_code", { code: exit });
  const block = `block.${code}`;
  if (block in catalogs.en) return t(block, vars);
  const status = `status.${code}`;
  if (status in catalogs.en) return t(status, vars);
  const update = `update.${code}`;
  if (update in catalogs.en) return t(update, vars);
  return code;
}

export const languageOptions: { id: string; labelKey: MessageKey }[] = [
  { id: "auto", labelKey: "lang.auto" },
  { id: "pt-BR", labelKey: "lang.pt-BR" },
  { id: "en", labelKey: "lang.en" },
  { id: "es", labelKey: "lang.es" },
];
