import { ref } from "vue";
import { BASE_PATH } from "./config";
import {
  OPERATORS,
  REGIONS,
  type RegionId,
  type TargetCityId,
  trackingCorridorKey,
} from "./stores/transitHelpers";

export type CityId = TargetCityId;

export const CITY_PREF = Object.fromEntries(
  OPERATORS.map((op) => [op.city, op.pref]),
) as Record<CityId, string>;

type PageRoute =
  | { name: "home" }
  | { name: "region"; region: RegionId }
  | { name: "admin" }
  | { name: "city"; city: CityId }
  | { name: "all"; city: CityId }
  | { name: "corridor"; city: CityId; code: string }
  | { name: "stop"; city: CityId; stopId: string };

const REGION_ID_SET = new Set<string>(REGIONS.map((r) => r.id));

function isRegionId(s: string): s is RegionId {
  return REGION_ID_SET.has(s);
}

const REGION_SLUG_PATTERN = REGIONS.map((r) => r.id)
  .sort((a, b) => b.length - a.length)
  .map((slug) => slug.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))
  .join("|");
const RE_REGION = new RegExp(`^/(${REGION_SLUG_PATTERN})/?$`, "i");

function isCityId(s: string): s is CityId {
  return Object.prototype.hasOwnProperty.call(CITY_PREF, s);
}

const LEGACY_CITY_SLUGS: Record<string, CityId> = {
  "trans-musi": "palembang",
  banjarmasin: "banjarbakula",
  banjarbaru: "banjarbakula",
};

const CITY_SLUG_PATTERN = [...OPERATORS.map((op) => op.city), ...Object.keys(LEGACY_CITY_SLUGS)]
  .sort((a, b) => b.length - a.length)
  .map((slug) => slug.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))
  .join("|");
const RE_CITY = new RegExp(`^/(${CITY_SLUG_PATTERN})/?$`, "i");
const RE_CITY_ALL = new RegExp(`^/(${CITY_SLUG_PATTERN})/semua/?$`, "i");
const RE_CITY_CORRIDOR = new RegExp(`^/(${CITY_SLUG_PATTERN})/rute/([^/]+)/?$`, "i");
const RE_CITY_STOP = new RegExp(`^/(${CITY_SLUG_PATTERN})/halte/([^/]+)/?$`, "i");

function resolveCitySlug(raw: string): CityId | null {
  const key = raw.toLowerCase();
  const mapped = LEGACY_CITY_SLUGS[key] ?? key;
  return isCityId(mapped) ? mapped : null;
}

function normalizeCorridorParam(raw: string, city: CityId): string | null {
  try {
    const decoded = decodeURIComponent(raw).trim().toUpperCase();
    if (!decoded) return null;
    return trackingCorridorKey(decoded, CITY_PREF[city]);
  } catch {
    return null;
  }
}

function stripBase(pathname: string): string {
  if (!BASE_PATH) return pathname || "/";
  if (pathname === BASE_PATH) return "/";
  if (pathname.startsWith(`${BASE_PATH}/`)) {
    return pathname.slice(BASE_PATH.length) || "/";
  }
  return pathname || "/";
}

function withBase(path: string): string {
  const normalized = path.startsWith("/") ? path : `/${path}`;
  if (!BASE_PATH) return normalized;
  return normalized === "/" ? `${BASE_PATH}/` : `${BASE_PATH}${normalized}`;
}

function parsePath(rawPathname: string): PageRoute {
  const pathname = stripBase(rawPathname);
  if (/^\/atmin\/?$/i.test(pathname)) {
    return { name: "admin" };
  }
  const regionMatch = pathname.match(RE_REGION);
  if (regionMatch) {
    const region = regionMatch[1].toLowerCase();
    if (isRegionId(region)) return { name: "region", region };
  }
  const cityMatch = pathname.match(RE_CITY);
  if (cityMatch) {
    const city = resolveCitySlug(cityMatch[1]);
    if (city) return { name: "city", city };
  }

  const cityAllMatch = pathname.match(RE_CITY_ALL);
  if (cityAllMatch) {
    const city = resolveCitySlug(cityAllMatch[1]);
    if (city) return { name: "all", city };
  }

  const cityCorridorMatch = pathname.match(RE_CITY_CORRIDOR);
  if (cityCorridorMatch) {
    const city = resolveCitySlug(cityCorridorMatch[1]);
    if (city) {
      const code = normalizeCorridorParam(cityCorridorMatch[2], city);
      if (code) return { name: "corridor", city, code };
    }
    return { name: "home" };
  }

  const cityStopMatch = pathname.match(RE_CITY_STOP);
  if (cityStopMatch) {
    const city = resolveCitySlug(cityStopMatch[1]);
    if (city) {
      try {
        const stopId = decodeURIComponent(cityStopMatch[2]).trim().toLowerCase();
        if (stopId) return { name: "stop", city, stopId };
      } catch {
      }
    }
    return { name: "home" };
  }

  if (pathname === "/semua" || pathname === "/semua/") {
    return { name: "all", city: "surabaya" };
  }
  const match = pathname.match(/^\/rute\/([^/]+)\/?$/i);
  if (match) {
    const code = normalizeCorridorParam(match[1], "surabaya");
    return code ? { name: "corridor", city: "surabaya", code } : { name: "home" };
  }
  return { name: "home" };
}

export const currentRoute = ref<PageRoute>(parsePath(window.location.pathname));

let internalDepth = 0;
const crossCityReturns: { toPath: string; fromPath: string }[] = [];

export function activeCity(): CityId {
  const r = currentRoute.value;
  return r.name === "home" || r.name === "region" || r.name === "admin" ? "surabaya" : r.city;
}

function navigate(path: string, options?: { replace?: boolean }) {
  const target = withBase(path);
  if (window.location.pathname !== target) {
    if (options?.replace) {
      window.history.replaceState({ depth: internalDepth }, "", target);
    } else {
      internalDepth++;
      window.history.pushState({ depth: internalDepth }, "", target);
    }
  }
  currentRoute.value = parsePath(window.location.pathname);
}

export function goHome() {
  crossCityReturns.length = 0;
  navigate("/");
}

export function goRegion(region: RegionId) {
  crossCityReturns.length = 0;
  navigate(`/${region}`);
}

export function goAdmin() {
  navigate("/atmin");
}

export function goCity(city: CityId) {
  crossCityReturns.length = 0;
  navigate(`/${city}`);
}

export function goAll(city?: CityId) {
  navigate(`/${city ?? activeCity()}/semua`);
}

export function goCorridor(code: string, city?: CityId) {
  const fromCity = activeCity();
  const fromPath = stripBase(window.location.pathname);
  const targetCity = city ?? fromCity;
  const norm = code.trim().toUpperCase();
  const target = trackingCorridorKey(norm, CITY_PREF[targetCity]);
  const targetPath = `/${targetCity}/rute/${encodeURIComponent(target)}`;
  if (city && city !== fromCity) {
    crossCityReturns.push({ toPath: targetPath, fromPath });
  }
  navigate(targetPath);
}

export function goStop(stopId: string, city?: CityId) {
  const targetCity = city ?? activeCity();
  const id = stopId.trim().toLowerCase();
  if (!id) return;
  navigate(`/${targetCity}/halte/${encodeURIComponent(id)}`);
}

export function goBackFromStop() {
  if (internalDepth > 0) {
    window.history.back();
  } else {
    goCity(activeCity());
  }
}

export function goBackFromCorridor() {
  const cur = stripBase(window.location.pathname);
  if (crossCityReturns.length > 0 && crossCityReturns[crossCityReturns.length - 1].toPath === cur) {
    const entry = crossCityReturns.pop()!;
    if (internalDepth > 0) {
      window.history.back();
    } else {
      navigate(entry.fromPath);
    }
    return;
  }
  goCity(activeCity());
}

window.addEventListener("popstate", (e: PopStateEvent) => {
  const stateDepth = (e.state as { depth?: unknown } | null)?.depth;
  internalDepth = typeof stateDepth === "number" ? stateDepth : 0;
  currentRoute.value = parsePath(window.location.pathname);
  const curPath = stripBase(window.location.pathname);
  while (
    crossCityReturns.length > 0 &&
    crossCityReturns[crossCityReturns.length - 1].toPath !== curPath
  ) {
    crossCityReturns.pop();
  }
});

