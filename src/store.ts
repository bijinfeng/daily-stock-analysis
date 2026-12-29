import { setColorScheme, signal, Storage } from "nsh";
import { setLocale } from "nsh/i18n";

export type Appearance = "system" | "light" | "dark";
export type AppLanguage = "system" | "zh-CN" | "en";

const KEY_APPEARANCE = "dsa.appearance.v1";
const KEY_LANGUAGE = "dsa.language.v1";

const appearanceSignal = signal<Appearance>("system");
const languageSignal = signal<AppLanguage>("system");

export const appearance = () => appearanceSignal();
export const appLanguage = () => languageSignal();

function persist(key: string, value: string) {
  void Storage.setItem(key, value).catch(() => {});
}

function applyAppearance(value: Appearance) {
  appearanceSignal.set(value);
  setColorScheme(value);
}

export function setAppearance(value: Appearance) {
  applyAppearance(value);
  persist(KEY_APPEARANCE, value);
}

function applyLanguage(value: AppLanguage) {
  languageSignal.set(value);
  setLocale(value === "system" ? null : value);
}

export function setAppLanguage(value: AppLanguage) {
  applyLanguage(value);
  persist(KEY_LANGUAGE, value);
}

function isAppearance(value: string | null): value is Appearance {
  return value === "system" || value === "light" || value === "dark";
}

function isLanguage(value: string | null): value is AppLanguage {
  return value === "system" || value === "zh-CN" || value === "en";
}

export function restorePreferences() {
  void Storage.getItem(KEY_APPEARANCE)
    .then((value) => {
      if (isAppearance(value)) applyAppearance(value);
    })
    .catch(() => {});
  void Storage.getItem(KEY_LANGUAGE)
    .then((value) => {
      if (isLanguage(value)) applyLanguage(value);
    })
    .catch(() => {});
}
