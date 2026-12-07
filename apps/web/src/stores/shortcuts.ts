import { ref, watch } from "vue";
import { currentRoute, type CityId } from "../router";
import { OPERATORS } from "./transitHelpers";

const KEY = "manabus.shortcuts.v1";
const MAX_SHORTCUTS = 3;

function isKnownCity(city: string): boolean {
  return OPERATORS.some((op) => op.city === city);
}

function load(): CityId[] {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((c): c is CityId => typeof c === "string" && isKnownCity(c))
      .slice(0, MAX_SHORTCUTS);
  } catch {
    return [];
  }
}

function save(list: CityId[]) {
  try {
    localStorage.setItem(KEY, JSON.stringify(list));
  } catch {
    /* storage unavailable */
  }
}

export const shortcutCities = ref<CityId[]>(load());

export function recordShortcut(city: CityId) {
  if (!isKnownCity(city)) return;
  if (shortcutCities.value[0] === city) return;
  const next = [city, ...shortcutCities.value.filter((c) => c !== city)].slice(0, MAX_SHORTCUTS);
  shortcutCities.value = next;
  save(next);
}

export function clearShortcuts() {
  shortcutCities.value = [];
  try {
    localStorage.removeItem(KEY);
  } catch {
    /* storage unavailable */
  }
}

watch(
  () => currentRoute.value,
  (r) => {
    if (r.name === "city" || r.name === "all" || r.name === "corridor") {
      recordShortcut(r.city);
    }
  },
  { immediate: true },
);

