import { markRaw } from "vue";
import { acceptHMRUpdate, defineStore } from "pinia";
import { io, type Socket } from "socket.io-client";
import { SOCKET_BASE, apiUrl } from "../config";
import { approxMeters, decodePolyline, projectPointOnLineRange, projectStopToLine } from "./polylineUtils";
import {
  type Bus,
  type BusStop,
  type CityPopup,
  type CombinedTrackingConfig,
  type Corridor,
  type CorridorLine,
  type Direction,
  type MenuLink,
  type RawStop,
  type UserLocation,
  OPERATORS,
  combinedTrackingForPref,
  compactCode,
  compareCorridorCodes,
  corridorCode,
  corridorDisplayName,
  corridorDisplayVia,
  corridorHasTwoDirections,
  corridorBadgeForKey,
  corridorKey,
  defaultCityGroups,
  defaultCorridorGroup,
  findCorridorByCode,
  formatStopLabel,
  isCombinedCorridor,
  isMergedCorridorCode,
  lookupCorridorValue,
  mergeGroupNames,
  normalizeColor,
  resolveCorridorAlias,
  resolveCorridorGroup,
  sameCorridorCode,
  trackingCorridorKey,
  wordOverlap,
} from "./transitHelpers";
import {
  corridorLegPoints,
  resolveStopDirectionForCorridor,
  stopServingCorridors,
} from "./arrivals";

export type { Bus, BusStop, CityPopup, CombinedTrackingConfig, Corridor, CorridorLine, MenuLink };
export {
  combinedTrackingForPref,
  compareCorridorCodes,
  contrastText,
  corridorBadgeLabel,
  corridorCode,
  corridorDisplayName,
  corridorDisplayVia,
  corridorHasTwoDirections,
  corridorBadgeForKey,
  corridorKey,
  defaultCityGroups,
  defaultCorridorGroup,
  extraStopRoutes,
  findCorridorByCode,
  formatIdleAge,
  formatOperatingHours,
  formatStopLabel,
  isCombinedCorridor,
  isMergedCorridorCode,
  lookupCorridorValue,
  mergeGroupNames,
  normalizeColor,
  resolveCorridorAlias,
  resolveCorridorGroup,
  sameCorridorCode,
  trackingCorridorKey,
} from "./transitHelpers";
export { stopServingCorridors } from "./arrivals";

const HALTE_PASAR_ATOM_2_FD10: BusStop = {
  sh_id: "0040338",
  sh_name: "Halte Pasar Atom 2",
  lat: -7.24275,
  lng: 112.74485,
  kor: "FD10",
  corridors: ["FD10", "FD4"],
  corridorColors: ["#c5cf3a", "#3500f5"],
  color: "#c5cf3a",
  toward: "Terminal Keputih",
};

const SIMO_KATRUNGAN_A: BusStop = {
  sh_id: "0042420-a",
  sh_name: "Halte Simo Katrungan Kidul A",
  lat: -7.26896,
  lng: 112.71546,
  kor: "R5",
  corridors: ["R5"],
  corridorColors: ["#f347ff"],
  color: "#f347ff",
  toward: "Halte Embong Malang",
};

const TERMINAL_JOYOBOYO_FD6: BusStop = {
  sh_id: "0040100",
  sh_name: "Terminal Joyoboyo",
  lat: -7.298991,
  lng: 112.736469,
  kor: "FD6",
  corridors: ["FD3", "FD4", "FD6", "FD9", "R1"],
  corridorColors: ["#7cb9c9", "#3500f5", "#da622e", "#ca2fc5", "#f72626"],
  color: "#da622e",
  toward: "Terminal Joyoboyo",
};

const TERMINAL_MAJALAYA_K6: BusStop = {
  sh_id: "0040630",
  sh_name: "Terminal Majalaya",
  lat: -7.047867,
  lng: 107.7602,
  kor: "K6",
  corridors: ["K6"],
  corridorColors: ["#f04b23"],
  color: "#f04b23",
  toward: "Terminal Majalaya",
};

const APARTEMEN_PUNCAK_KERTAJAYA_A_FD11: BusStop = {
  sh_id: "0043398-a",
  sh_name: "Halte Apartemen Puncak Kertajaya A",
  lat: -7.28909,
  lng: 112.78742,
  kor: "11",
  corridors: ["11"],
  corridorColors: ["#2b2727"],
  color: "#2b2727",
  toward: "Terminal Bulak",
};

const T_O_W_FD8: BusStop = {
  sh_id: "0043756",
  sh_name: "T.O.W",
  lat: -7.218396,
  lng: 112.653005,
  kor: "8",
  corridors: ["8"],
  corridorColors: ["#0e278b"],
  color: "#0e278b",
  toward: "Halte Unesa",
};

const TAMBAK_SARIOSO_B_FD8: BusStop = {
  sh_id: "0043770-b",
  sh_name: "Tambak Sarioso B",
  lat: -7.22601,
  lng: 112.66628,
  kor: "8",
  corridors: ["8"],
  corridorColors: ["#0e278b"],
  color: "#0e278b",
  toward: "Halte Unesa",
};

const HALTE_JONO_SOEWOJO_2_FD8: BusStop = {
  sh_id: "0037935",
  sh_name: "Halte Jono Soewojo 2",
  lat: -7.28452,
  lng: 112.681359,
  kor: "8",
  corridors: ["8", "R2"],
  corridorColors: ["#0e278b", "#009683"],
  color: "#0e278b",
  toward: "T.O.W",
};

const HALTE_BANDA_A_FD7: BusStop = {
  sh_id: "0043744-a",
  sh_name: "Halte Banda A",
  lat: -7.26793,
  lng: 112.7515,
  kor: "7",
  corridors: ["7"],
  corridorColors: ["#4e89b7"],
  color: "#4e89b7",
  toward: "Terminal Bratang",
};

const PUNCAK_PERMAI_UTARA_B_FD5: BusStop = {
  sh_id: "0040427-b",
  sh_name: "Halte Puncak Permai Utara B",
  lat: -7.27522,
  lng: 112.68558,
  kor: "5",
  corridors: ["5"],
  corridorColors: ["#607b38"],
  color: "#607b38",
  toward: "Halte RS Bhakti Dharma Husada",
};

const GEMBONG_TEBASAN_A_FD4: BusStop = {
  sh_id: "0043671-a",
  sh_name: "Halte Gembong Tebasan A",
  lat: -7.24536,
  lng: 112.75043,
  kor: "4",
  corridors: ["4"],
  corridorColors: ["#3500f5"],
  color: "#3500f5",
  toward: "Terminal Kasuari",
};

function moveStopAfter(stops: BusStop[], moveId: string, anchorId: string): void {
  const moveIdx = stops.findIndex((s) => s.sh_id === moveId);
  const anchorIdx = stops.findIndex((s) => s.sh_id === anchorId);
  if (moveIdx < 0 || anchorIdx < 0 || moveIdx >= anchorIdx) return;
  const [item] = stops.splice(moveIdx, 1);
  stops.splice(anchorIdx, 0, item);
}

function moveStopBefore(stops: BusStop[], moveId: string, anchorId: string): void {
  const moveIdx = stops.findIndex((s) => s.sh_id === moveId);
  const anchorIdx = stops.findIndex((s) => s.sh_id === anchorId);
  if (moveIdx < 0 || anchorIdx < 0 || moveIdx <= anchorIdx) return;
  const [item] = stops.splice(moveIdx, 1);
  stops.splice(anchorIdx, 0, item);
}

function insertStopBefore(stops: BusStop[], newStop: BusStop, anchorId: string): void {
  if (stops.some((s) => s.sh_id === newStop.sh_id)) return;
  const anchorIdx = stops.findIndex((s) => s.sh_id === anchorId);
  if (anchorIdx < 0) return;
  stops.splice(anchorIdx, 0, newStop);
}

function insertStopAfter(stops: BusStop[], newStop: BusStop, anchorId: string): void {
  if (stops.some((s) => s.sh_id === newStop.sh_id)) return;
  const anchorIdx = stops.findIndex((s) => s.sh_id === anchorId);
  if (anchorIdx < 0) return;
  stops.splice(anchorIdx + 1, 0, newStop);
}

function replaceStop(stops: BusStop[], targetId: string, replacement: BusStop): BusStop[] {
  return stops.map((s) => (s.sh_id === targetId ? replacement : s));
}

const FD12_A_SKIP_STOPS = new Set(["0037962", "0037963", "0037350", "0037351"]);

function normalizeLegStops(
  code: string,
  dir: Direction,
  stops: BusStop[],
  pref = "3501",
): BusStop[] {
  if (pref === "63") {
    const normCode = code.trim().toUpperCase();
    if (normCode === "K6" && dir === "a") {
      const last = stops[stops.length - 1];
      if (!last || last.sh_id !== TERMINAL_MAJALAYA_K6.sh_id) {
        const existing = stops.find((s) => s.sh_id === TERMINAL_MAJALAYA_K6.sh_id);
        const rest = existing
          ? stops.filter((s) => s.sh_id !== TERMINAL_MAJALAYA_K6.sh_id)
          : stops;
        return [...rest, existing ?? TERMINAL_MAJALAYA_K6];
      }
    }
    return stops;
  }
  if (pref !== "3501") return stops;
  const normCode = /^\d+$/.test(code) ? `FD${code}` : code;
  if (normCode === "FD4" && dir === "a") {
    return replaceStop(stops, "0043671", GEMBONG_TEBASAN_A_FD4);
  }
  if (normCode === "FD4" && dir === "b") {
    return stops.filter((s) => s.sh_id !== "0040334");
  }
  if (normCode === "FD5" && dir === "a") {
    const out = stops.map((s) =>
      s.sh_id === "0040427"
        ? markRaw({ ...s, toward: "Park and Ride Mayjen Sungkono" })
        : s,
    );
    moveStopAfter(out, "0040469", "0040196");
    return out;
  }
  if (normCode === "FD5" && dir === "b") {
    return replaceStop(stops, "0040427", PUNCAK_PERMAI_UTARA_B_FD5);
  }
  if (normCode === "FD10" && dir === "a") {
    const out = [...stops];
    moveStopAfter(out, "0040338", "0040334");
    return out;
  }
  if (normCode === "FD10" && dir === "b") {
    const seen = new Set<string>();
    const out: BusStop[] = [];
    for (const s of stops) {
      const next = s.sh_id === "0040334" ? HALTE_PASAR_ATOM_2_FD10 : s;
      if (seen.has(next.sh_id)) continue;
      seen.add(next.sh_id);
      out.push(next);
    }
    return out;
  }
  if (normCode === "FD6" && dir === "b") {
    const out = [...stops];
    moveStopBefore(out, "0040124", "0040125");
    const last = out[out.length - 1];
    if (last && last.sh_id !== "0040100") {
      const existing = out.find((s) => s.sh_id === "0040100") ?? TERMINAL_JOYOBOYO_FD6;
      out.push(existing);
    }
    return out;
  }
  if (normCode === "FD8" && dir === "a") {
    const cleaned = stops.filter((s) => s.sh_id !== "0044472");
    const tow = cleaned.find((s) => s.sh_id === "0043756") ?? T_O_W_FD8;
    const out = cleaned[0]?.sh_id === "0043756" ? [...cleaned] : [tow, ...cleaned];
    if (!out.some((s) => s.sh_id === TAMBAK_SARIOSO_B_FD8.sh_id)) {
      let lastTowIdx = -1;
      for (let i = out.length - 1; i >= 0; i--) {
        if (out[i].sh_id === "0043756") {
          lastTowIdx = i;
          break;
        }
      }
      if (lastTowIdx >= 0) {
        out.splice(lastTowIdx + 1, 0, TAMBAK_SARIOSO_B_FD8);
      }
    }
    return out;
  }
  if (normCode === "FD8" && dir === "b") {
    const trimmed = stops.filter((s) => s.sh_id !== "0044397");
    return replaceStop(trimmed, "0037374", HALTE_JONO_SOEWOJO_2_FD8);
  }
  if (normCode === "FD11" && dir === "a") {
    const out = [...stops];
    insertStopAfter(out, APARTEMEN_PUNCAK_KERTAJAYA_A_FD11, "0043379");
    return out;
  }
  if (normCode === "FD12" && dir === "a") {
    return stops.filter((s) => !FD12_A_SKIP_STOPS.has(s.sh_id));
  }
  if (normCode === "FD13" && dir === "a") {
    return stops.filter((s) => s.sh_id !== "0044434");
  }
  if (normCode === "FD13" && dir === "b") {
    return stops.filter((s) => s.sh_id !== "0044435");
  }
  if (normCode === "R5" && dir === "a") {
    const seen = new Set<string>();
    const out: BusStop[] = [];
    for (const s of stops) {
      const next = s.sh_id === "0042420" ? SIMO_KATRUNGAN_A : s;
      if (seen.has(next.sh_id)) continue;
      seen.add(next.sh_id);
      out.push(next);
    }
    return out;
  }
  if (normCode === "FD9" && dir === "b") {
    const out = [...stops];
    moveStopAfter(out, "0043816", "0037944");
    return out;
  }
  if (normCode !== "FD7" || dir !== "b") return stops;
  const out = [...stops];
  moveStopAfter(out, "0043744", "0043421");
  moveStopAfter(out, "0040353", "0043744");
  insertStopBefore(out, HALTE_BANDA_A_FD7, "0043421");
  return out;
}

function insertStopsAlongPolyline(
  baseStops: BusStop[],
  extraStops: BusStop[],
  corridor: Corridor | undefined,
  dir: Direction,
): BusStop[] {
  const existingIds = new Set(baseStops.map((s) => s.sh_id));
  const uniqueExtras: BusStop[] = [];
  for (const s of extraStops) {
    if (existingIds.has(s.sh_id)) continue;
    existingIds.add(s.sh_id);
    uniqueExtras.push(s);
  }
  if (uniqueExtras.length === 0) return baseStops;
  const line = corridor ? corridorLegPoints(corridor, dir) : [];
  if (line.length < 2) return [...baseStops, ...uniqueExtras];

  const items: { stop: BusStop; pos: number; order: number }[] = [];
  let cursor = 0;
  for (let i = 0; i < baseStops.length; i++) {
    const s = baseStops[i];
    let proj = projectPointOnLineRange(
      s.lat,
      s.lng,
      line,
      Math.max(0, cursor - 80),
      Infinity,
    );
    if (proj.dist > 140) {
      proj = projectStopToLine(s.lat, s.lng, line);
    }
    const pos = Math.max(cursor, proj.pos);
    cursor = pos;
    items.push({ stop: s, pos, order: i });
  }
  for (let j = 0; j < uniqueExtras.length; j++) {
    const extra = uniqueExtras[j];
    const pos = projectStopToLine(extra.lat, extra.lng, line).pos;
    items.push({ stop: extra, pos, order: baseStops.length + j });
  }
  items.sort((a, b) => a.pos - b.pos || a.order - b.order);
  return items.map((item) => item.stop);
}

function fallbackLegStops(
  stops: BusStop[],
  corridor: Corridor | undefined,
  dir: Direction,
): BusStop[] {
  if (!corridor) return stops;
  const lineA = corridorLegPoints(corridor, "a");
  const lineB = corridorLegPoints(corridor, "b");
  const activeLine = dir === "a" ? lineA : lineB;
  const otherLine = dir === "a" ? lineB : lineA;
  if (activeLine.length < 2) return stops;

  const origin = (corridor.origin ?? "").trim().toLowerCase();
  const toward = (corridor.toward ?? "").trim().toLowerCase();
  const targetToward = dir === "a" ? toward : origin;
  const startPt = activeLine[0];
  const endPt = activeLine[activeLine.length - 1];

  const matched: { stop: BusStop; pos: number }[] = [];
  for (const stop of stops) {
    const { dist: d1, pos } = projectStopToLine(stop.lat, stop.lng, activeLine);
    const d2 =
      otherLine.length >= 2
        ? projectStopToLine(stop.lat, stop.lng, otherLine).dist
        : Infinity;
    const nearTerminal =
      approxMeters([stop.lat, stop.lng], startPt) <= 70 ||
      approxMeters([stop.lat, stop.lng], endPt) <= 70;
    const forcedDir = resolveStopDirectionForCorridor(stop, corridor);
    if (forcedDir !== null && forcedDir !== dir && !nearTerminal) {
      continue;
    }
    const stopTw = stop.toward.toLowerCase();
    const towardMatch =
      targetToward.length > 0 &&
      (stopTw === targetToward || wordOverlap(stopTw, targetToward) > 0);
    const tieBreak = Math.abs(d1 - d2) <= 15 && towardMatch;

    if (d1 <= 65 && (d1 <= d2 + 2 || nearTerminal || tieBreak)) {
      matched.push({ stop, pos });
    }
  }
  if (matched.length === 0) return stops;
  matched.sort((a, b) => a.pos - b.pos);
  return matched.map((m) => m.stop);
}

const LINKED_STOP_ROUTES: Record<string, { code: string; color: string }[]> = {
  "0043723": [{ code: "FD7", color: "#4e89b7" }],
  "0043711": [{ code: "R1", color: "#f72626" }],
  "0037935": [{ code: "8", color: "#0e278b" }],
};

const STOP_COORD_OVERRIDES: Record<string, [number, number]> = {
  "0040338": [-7.24275, 112.74485],
  "0041330": [-7.34335, 112.78639],
  "0043393": [-7.24098, 112.79780],
};

function normalizeStopRow(
  r: RawStop,
  pref = "3501",
  fallbackKor?: string,
  fallbackColor?: string,
): BusStop | null {
  const lat = Number(r.sh_lat);
  const lng = Number(r.sh_lng);
  if (!Number.isFinite(lat) || !Number.isFinite(lng) || (lat === 0 && lng === 0)) {
    return null;
  }
  const isSurabaya = pref === "3501";
  const rawCodes = String(r.in_koridor || r.kor || fallbackKor || "")
    .split("|")
    .map((x) => x.trim().toUpperCase());
  const rawColors = String(r.color_koridor || r.color || fallbackColor || "")
    .split("|")
    .map((x) => normalizeColor(x) ?? "#64748b");
  const corridors: string[] = [];
  const corridorColors: string[] = [];
  for (let i = 0; i < rawCodes.length; i++) {
    const code = rawCodes[i];
    if (!code || isMergedCorridorCode(code, pref) || corridors.includes(code)) continue;
    corridors.push(code);
    corridorColors.push(
      rawColors[i] ?? normalizeColor(r.color) ?? fallbackColor ?? "#64748b",
    );
  }
  if (corridors.length === 0) {
    if (!fallbackKor || isMergedCorridorCode(fallbackKor, pref)) return null;
    corridors.push(fallbackKor);
    corridorColors.push(fallbackColor ?? "#64748b");
  }

  const rawKor = String(r.kor ?? fallbackKor ?? "").trim().toUpperCase();
  const mappedKor = rawKor ? trackingCorridorKey(rawKor, pref) : "";
  const preferredIdx = isSurabaya ? corridors.indexOf("R1") : -1;
  const kor =
    !rawKor || isMergedCorridorCode(rawKor, pref)
      ? preferredIdx >= 0
        ? "R1"
        : corridors.includes(mappedKor)
          ? mappedKor
          : corridors[0]
      : rawKor;
  const korIdx = corridors.indexOf(kor);
  const color =
    (korIdx >= 0 ? corridorColors[korIdx] : undefined) ??
    (isMergedCorridorCode(rawKor, pref) ? corridorColors[0] : normalizeColor(r.color)) ??
    corridorColors[0] ??
    fallbackColor ??
    "#64748b";

  const shId = String(r.sh_id ?? `${lat},${lng}`);
  const coordOverride = isSurabaya ? STOP_COORD_OVERRIDES[shId] : undefined;
  for (const extra of isSurabaya ? (LINKED_STOP_ROUTES[shId] ?? []) : []) {
    if (!corridors.includes(extra.code)) {
      corridors.push(extra.code);
      corridorColors.push(extra.color);
    }
  }

  return markRaw({
    sh_id: shId,
    sh_name: formatStopLabel(String(r.sh_name ?? "Halte").trim()),
    lat: coordOverride ? coordOverride[0] : lat,
    lng: coordOverride ? coordOverride[1] : lng,
    kor,
    corridors,
    corridorColors,
    color,
    toward: formatStopLabel(String(r.toward ?? "").trim()),
    bold: Boolean(r.bold),
  });
}

function buildNormalizedStops(rows: RawStop[], pref: string): BusStop[] {
  const stops: BusStop[] = [];
  for (const r of rows) {
    const stop = normalizeStopRow(r, pref);
    if (stop) stops.push(stop);
  }
  let filtered = stops;
  if (pref === "3501") {
    const hasR1Blauran = stops.some((s) => s.sh_id === "0043723");
    filtered = stops
      .filter((s) => s.sh_id !== "0044472" && (!hasR1Blauran || s.sh_id !== "0043711"))
      .map((s) =>
        s.sh_id === "0040427"
          ? markRaw({ ...s, toward: "Park and Ride Mayjen Sungkono" })
          : s,
      );
    const syntheticPairs: [string, BusStop][] = [
      ["0042420", SIMO_KATRUNGAN_A],
      ["0043398", APARTEMEN_PUNCAK_KERTAJAYA_A_FD11],
      ["0043770", TAMBAK_SARIOSO_B_FD8],
      ["0043744", HALTE_BANDA_A_FD7],
      ["0040427", PUNCAK_PERMAI_UTARA_B_FD5],
      ["0043671", GEMBONG_TEBASAN_A_FD4],
    ];
    for (const [siblingId, synth] of syntheticPairs) {
      if (
        filtered.some((s) => s.sh_id === siblingId) &&
        !filtered.some((s) => s.sh_id === synth.sh_id)
      ) {
        filtered.push(markRaw(synth));
      }
    }
  }
  return filtered;
}

const STALE_AFTER_S = 5 * 60;
const PARKED_AFTER_S = 10 * 60;
const DROP_AFTER_S = 60 * 60;

let pruneTimer: ReturnType<typeof setInterval> | null = null;
let geoWatchId: number | null = null;
let syncChannel: BroadcastChannel | null = null;
let visibilityHandler: (() => void) | null = null;
let onlineHandler: (() => void) | null = null;
let shouldPanToUser = false;
const fetchingLegs = new Set<string>();

function geolocationErrorMessage(code: number): string {
  if (code === 1) return "Izin lokasi ditolak";
  if (code === 2) return "Lokasi tidak tersedia";
  if (code === 3) return "Waktu pencarian lokasi habis";
  return "Gagal mendapatkan lokasi";
}

interface CitySnapshot {
  corridors: Corridor[];
  corridorGroups: string[];
  stops: BusStop[];
  legStops: Record<string, BusStop[]>;
}

interface StoredCityPayload {
  savedAt: number;
  corridors: Corridor[];
  corridorGroups?: string[];
  stops: BusStop[];
}

const CITY_STORAGE_PREFIX = "ndibise-city-v1:";
const CITY_STORAGE_TTL_MS = 7 * 24 * 60 * 60 * 1000;
const ADMIN_SYNC_CHANNEL = "ndibise-admin-sync";
const cityCache = new Map<string, CitySnapshot>();
const prefetchingCities = new Set<string>();

function readStoredCity(
  pref: string,
): { corridors: Corridor[]; corridorGroups: string[]; stops: BusStop[] } | null {
  if (typeof localStorage === "undefined") return null;
  try {
    const raw = localStorage.getItem(`${CITY_STORAGE_PREFIX}${pref}`);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<StoredCityPayload>;
    if (typeof parsed?.savedAt === "number" && Date.now() - parsed.savedAt > CITY_STORAGE_TTL_MS) {
      try {
        localStorage.removeItem(`${CITY_STORAGE_PREFIX}${pref}`);
      } catch {
      }
      return null;
    }
    if (
      typeof parsed?.savedAt === "number" &&
      Array.isArray(parsed.corridors) &&
      Array.isArray(parsed.stops) &&
      parsed.corridors.length > 0 &&
      parsed.stops.length > 0
    ) {
      return {
        corridors: parsed.corridors.map((c) => markRaw(c)),
        corridorGroups: Array.isArray(parsed.corridorGroups)
          ? parsed.corridorGroups.map((g) => String(g ?? "").trim()).filter(Boolean)
          : [],
        stops: parsed.stops.map((s) => markRaw(s)),
      };
    }
  } catch {
  }
  return null;
}

function writeStoredCity(
  pref: string,
  corridors: Corridor[],
  stops: BusStop[],
  corridorGroups: string[] = [],
): void {
  if (typeof localStorage === "undefined" || corridors.length === 0 || stops.length === 0) {
    return;
  }
  try {
    const payload: StoredCityPayload = {
      savedAt: Date.now(),
      corridors,
      corridorGroups,
      stops,
    };
    localStorage.setItem(`${CITY_STORAGE_PREFIX}${pref}`, JSON.stringify(payload));
  } catch {
  }
}

function sameStopIdentity(a: BusStop, b: BusStop): boolean {
  if (a.sh_id === b.sh_id) return true;
  if (a.sh_id.startsWith("custom-") || b.sh_id.startsWith("custom-")) return false;
  return (
    a.sh_name.trim().toLowerCase() === b.sh_name.trim().toLowerCase() &&
    a.lat.toFixed(3) === b.lat.toFixed(3) &&
    a.lng.toFixed(3) === b.lng.toFixed(3)
  );
}

function mergeCombinedStops(
  legA: BusStop[],
  legB: BusStop[],
  extras: BusStop[],
  customA = false,
  customB = false,
): BusStop[] {
  const dedupeLeg = (list: BusStop[]): BusStop[] => {
    const res: BusStop[] = [];
    for (const stop of list) {
      if (res.length > 0 && sameStopIdentity(res[res.length - 1], stop)) {
        continue;
      }
      res.push(stop);
    }
    return res;
  };

  const cleanA = customA ? [...legA] : dedupeLeg(legA);
  const cleanB = customB ? [...legB] : dedupeLeg(legB);
  const out: BusStop[] = [...cleanA];

  if (cleanB.length > 0) {
    const startIdx =
      !customA && !customB && out.length > 0 && sameStopIdentity(out[out.length - 1], cleanB[0])
        ? 1
        : 0;
    for (let i = startIdx; i < cleanB.length; i++) {
      out.push(cleanB[i]);
    }
  }

  if (extras.length > 0) {
    const outIds = new Set(out.map((s) => s.sh_id));
    const outNameCoords = new Set(
      out.map((s) => `${s.sh_name.trim().toLowerCase()}|${s.lat.toFixed(3)},${s.lng.toFixed(3)}`),
    );
    for (const stop of extras) {
      const nameKey = `${stop.sh_name.trim().toLowerCase()}|${stop.lat.toFixed(3)},${stop.lng.toFixed(3)}`;
      if (outIds.has(stop.sh_id)) continue;
      if (!stop.sh_id.startsWith("custom-") && outNameCoords.has(nameKey)) continue;
      outIds.add(stop.sh_id);
      outNameCoords.add(nameKey);
      out.push(stop);
    }
  }

  return out;
}

const HIDE_COMBINED_STORAGE_KEY = "manabus.hideCombined.v1";
const SHOW_MAIN_BRT_STORAGE_KEY = "manabus.showMainBrt.v1";
const SHOW_NBRT_LINTAS_STORAGE_KEY = "manabus.showNbrtLintas.v1";
const SHOW_MIKROTRANS_STORAGE_KEY = "manabus.showMikrotrans.v1";
const SHOW_TRANSJABODETABEK_STORAGE_KEY = "manabus.showTransJabodetabek.v1";
const SHOW_TRANSBANDARA_STORAGE_KEY = "manabus.showTransBandara.v1";
const SHOW_ROYALTRANS_STORAGE_KEY = "manabus.showRoyaltrans.v1";
const SHOW_ROUTE_LINES_STORAGE_KEY = "manabus.showRouteLines.v1";

function loadBoolStorage(key: string, defaultVal = false): boolean {
  if (typeof localStorage === "undefined") return defaultVal;
  try {
    const raw = localStorage.getItem(key);
    if (raw === null) return defaultVal;
    return raw === "1";
  } catch {
    return defaultVal;
  }
}

function saveBoolStorage(key: string, val: boolean): void {
  try {
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(key, val ? "1" : "0");
    }
  } catch {
  }
}

export interface TjStopArrival {
  bus_id: string;
  bus_name: string;
  corridor: string;
  color: string;
  eta_minutes: number;
  is_arriving_now: boolean;
  distance_m: number;
  segment_text: string;
  destination?: string | null;
  speed_kmh?: number | null;
}

export interface FocusedTjRoute {
  code: string;
  name: string;
  desc: string;
  color: string;
  isMikrotrans?: boolean;
  segments: [number, number][][];
  stops: BusStop[];
}

const TJ_BRT_CORE_SET = new Set([
  "1",
  "2",
  "3",
  "4",
  "5",
  "6",
  "7",
  "8",
  "9",
  "10",
  "11",
  "12",
  "13",
  "14",
]);

export function isMainBrtCorridor(code?: string | null): boolean {
  if (!code) return false;
  return TJ_BRT_CORE_SET.has(code.trim().toUpperCase());
}

export function isTjMikrotransRoute(
  code?: string | null,
  vehicleTypeOrDesc?: string | null,
): boolean {
  const vt = vehicleTypeOrDesc?.toLowerCase().trim() ?? "";
  if (vt === "mikro" || vt.includes("mikrotrans") || vt.includes("jaklingko")) return true;
  return (code?.trim().toUpperCase() ?? "").startsWith("JAK");
}

export function isTjTransBandaraRoute(code?: string | null): boolean {
  if (!code) return false;
  return /^SH\d/i.test(code.trim());
}

const TJ_ROYALTRANS_SET = new Set([
  "1K",
  "1T",
  "1U",
  "6P",
  "B13",
  "B14",
  "D31",
  "D32",
  "S12",
  "S13",
  "S14",
  "S31",
]);

export function isTjRoyaltransRoute(
  code?: string | null,
  vehicleTypeOrDesc?: string | null,
): boolean {
  const vt = vehicleTypeOrDesc?.toLowerCase() ?? "";
  if (vt.includes("royaltrans")) return true;
  if (!code) return false;
  return TJ_ROYALTRANS_SET.has(code.trim().toUpperCase());
}

export function isTjTransJabodetabekRoute(code?: string | null): boolean {
  if (!code) return false;
  const norm = code.trim().toUpperCase();
  if (/^SH\d/.test(norm)) return false;
  return /^[STDBP]\d/.test(norm);
}

export function tjRouteCategoryLabel(code?: string | null, desc?: string | null): string {
  if (isMainBrtCorridor(code)) return "BRT";
  if (isTjMikrotransRoute(code, desc)) return "MikroTrans";
  if (isTjTransBandaraRoute(code)) return "TransBandara";
  if (isTjRoyaltransRoute(code, desc)) return "Royaltrans";
  if (isTjTransJabodetabekRoute(code)) return "TransJabodetabek";
  const lower = (desc ?? "").trim().toLowerCase();
  if (lower === "brt" || lower === "lintas") return "Lintas BRT";
  if (lower === "bus wisata" || lower === "wisata") return "Bus Wisata";
  return "Non-BRT";
}

export function isTjVisibleInOverview(
  code: string | null | undefined,
  vehicleTypeOrDesc: string | null | undefined,
  showMainBrt: boolean,
  showNbrtLintas: boolean,
  showMikrotrans: boolean,
  showTransJabodetabek: boolean,
  showTransBandara: boolean,
  showRoyaltrans = false,
): boolean {
  if (isMainBrtCorridor(code)) return showMainBrt;
  if (isTjMikrotransRoute(code, vehicleTypeOrDesc)) return showMikrotrans;
  if (isTjTransBandaraRoute(code)) return showTransBandara;
  if (isTjRoyaltransRoute(code, vehicleTypeOrDesc)) return showRoyaltrans;
  if (isTjTransJabodetabekRoute(code)) return showTransJabodetabek;
  return showNbrtLintas;
}

const tjRouteCache = new Map<string, FocusedTjRoute>();
let tjNetworkPromise: Promise<void> | null = null;
let tjNetworkPollTimer: ReturnType<typeof setTimeout> | null = null;
let tjNetworkPollAttempts = 0;
let tjNetworkUpdatedAt = 0;
let tjNetworkLastFetchMs = 0;

function cancelTjNetworkPoll(): void {
  if (tjNetworkPollTimer !== null) {
    clearTimeout(tjNetworkPollTimer);
    tjNetworkPollTimer = null;
  }
}

function normalizeTjSearchCode(raw: string): string {
  const upper = raw.trim().toUpperCase();
  const jak = upper.match(/^JAK[\s.]?(\d+[A-Z]?)$/);
  if (jak) return `JAK.${jak[1]}`;
  return upper;
}

export function tjRouteToCorridor(r: FocusedTjRoute, via?: string): Corridor {
  return markRaw({
    id: r.code,
    kor: r.code,
    route_name: r.name || `Koridor ${r.code}`,
    via: via ?? null,
    color: r.color,
    pref: "3101",
  });
}

function buildTjBrtCorridors(routes: FocusedTjRoute[]): Corridor[] {
  return routes
    .filter((r) => isMainBrtCorridor(r.code))
    .sort((a, b) => Number(a.code) - Number(b.code))
    .map((r) => tjRouteToCorridor(r, tjRouteCategoryLabel(r.code, r.desc)));
}

function parseTjRoutePayload(
  data: unknown,
  fallbackCode: string,
  fallbackColor?: string,
): FocusedTjRoute | null {
  if (!data || typeof data !== "object") return null;
  const obj = data as Record<string, unknown>;
  const code = String(obj.code || fallbackCode).trim().toUpperCase();
  if (!code) return null;
  const desc = String(obj.category || "");
  const isMikrotrans = desc === "mikro" || isTjMikrotransRoute(code, desc);
  const color =
    normalizeColor(typeof obj.color === "string" ? obj.color : undefined) ??
    normalizeColor(fallbackColor) ??
    "#00609C";
  const polylines = Array.isArray(obj.polylines)
    ? obj.polylines.filter((p): p is string => typeof p === "string")
    : [];
  const segments = polylines
    .map((enc) => decodePolyline(enc))
    .filter((pts) => pts.length >= 2);
  const rawStops = Array.isArray(obj.stops) ? (obj.stops as Record<string, unknown>[]) : [];
  const stops: BusStop[] = [];
  for (const r of rawStops) {
    if (!r || typeof r !== "object") continue;
    const lat = Number(r.lat);
    const lng = Number(r.lng);
    if (!Number.isFinite(lat) || !Number.isFinite(lng) || (lat === 0 && lng === 0)) continue;
    const stopId = String(r.id ?? "").trim();
    const stopName = String(r.name ?? "").trim();
    if (!stopId || !stopName) continue;
    const kor = String(r.corridor ?? code).trim().toUpperCase();
    const stopColor =
      normalizeColor(typeof r.color === "string" ? r.color : undefined) ?? color;
    stops.push(
      markRaw({
        sh_id: stopId,
        sh_name: stopName,
        lat,
        lng,
        kor,
        corridors: [kor],
        corridorColors: [stopColor],
        color: stopColor,
        toward: "",
        isHalte: r.is_hub === true,
      }),
    );
  }
  return markRaw({
    code,
    name: String(obj.name || code),
    desc,
    color,
    isMikrotrans,
    segments,
    stops,
  });
}

function parseTjNetworkStops(rawStops: unknown): BusStop[] {
  if (!Array.isArray(rawStops)) return [];
  const out: BusStop[] = [];
  for (const item of rawStops) {
    if (!item || typeof item !== "object") continue;
    const obj = item as Record<string, unknown>;
    const lat = Number(obj.lat);
    const lng = Number(obj.lng);
    if (!Number.isFinite(lat) || !Number.isFinite(lng) || (lat === 0 && lng === 0)) continue;
    const sh_id = String(obj.id ?? "").trim();
    const sh_name = String(obj.name ?? "").trim();
    if (!sh_id || !sh_name) continue;
    const corridors = Array.isArray(obj.corridors)
      ? obj.corridors.map((c) => String(c ?? "").trim().toUpperCase()).filter(Boolean)
      : [];
    const corridorColors = Array.isArray(obj.corridor_colors)
      ? obj.corridor_colors.map((c) => normalizeColor(String(c ?? "")) ?? "#00609C")
      : [];
    const kor = String(obj.primary_corridor ?? corridors[0] ?? "").trim().toUpperCase();
    const color =
      normalizeColor(typeof obj.color === "string" ? obj.color : undefined) ??
      corridorColors[0] ??
      "#00609C";
    out.push(
      markRaw({
        sh_id,
        sh_name,
        lat,
        lng,
        kor,
        corridors: corridors.length > 0 ? corridors : kor ? [kor] : [],
        corridorColors: corridorColors.length > 0 ? corridorColors : [color],
        color,
        toward: "",
        isHalte: obj.is_hub === true,
      }),
    );
  }
  return out;
}

function enrichTjStops(routeStops: BusStop[], allStops: BusStop[]): BusStop[] {
  if (routeStops.length === 0 || allStops.length === 0) return routeStops;
  const byId = new Map<string, BusStop>();
  for (const st of allStops) {
    byId.set(st.sh_id, st);
  }
  return routeStops.map((st) => {
    const full = byId.get(st.sh_id);
    if (!full) return st;
    return markRaw({
      ...st,
      corridors: full.corridors.length > 0 ? full.corridors : st.corridors,
      corridorColors: full.corridorColors.length > 0 ? full.corridorColors : st.corridorColors,
      isHalte: full.isHalte,
    });
  });
}

function tjRouteToCorridorLine(route: FocusedTjRoute): CorridorLine {
  return {
    code: route.code,
    name: route.name || route.code,
    via: route.desc || null,
    color: route.color,
    segments: route.segments,
  };
}

function loadHideCombinedByPref(): Record<string, boolean> {
  if (typeof localStorage === "undefined") return {};
  try {
    const raw = localStorage.getItem(HIDE_COMBINED_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object") return {};
    const out: Record<string, boolean> = {};
    for (const [k, v] of Object.entries(parsed)) {
      if (v === true) out[k] = true;
    }
    return out;
  } catch {
    return {};
  }
}

function saveHideCombinedByPref(map: Record<string, boolean>): void {
  if (typeof localStorage === "undefined") return;
  try {
    localStorage.setItem(HIDE_COMBINED_STORAGE_KEY, JSON.stringify(map));
  } catch {
  }
}

export const useBusStore = defineStore("buses", {
  state: () => ({
    buses: {} as Record<string, Bus>,
    busesVersion: 0,
    corridors: [] as Corridor[],
    corridorGroups: [] as string[],
    stops: [] as BusStop[],
    legStops: {} as Record<string, BusStop[]>,
    customOrderLegs: {} as Record<string, boolean>,
    loadingLegs: {} as Record<string, boolean>,
    loadingCorridors: false,
    loadedPref: null as string | null,
    selectedCorridor: null as string | null,
    hideCombinedByPref: loadHideCombinedByPref(),
    showMainBrt: loadBoolStorage(SHOW_MAIN_BRT_STORAGE_KEY, true),
    showNbrtLintas: loadBoolStorage(SHOW_NBRT_LINTAS_STORAGE_KEY),
    showMikrotrans: loadBoolStorage(SHOW_MIKROTRANS_STORAGE_KEY),
    showTransJabodetabek: loadBoolStorage(SHOW_TRANSJABODETABEK_STORAGE_KEY),
    showTransBandara: loadBoolStorage(SHOW_TRANSBANDARA_STORAGE_KEY),
    showRoyaltrans: loadBoolStorage(SHOW_ROYALTRANS_STORAGE_KEY),
    showRouteLines: loadBoolStorage(SHOW_ROUTE_LINES_STORAGE_KEY, true),
    tjAllRoutes: [] as FocusedTjRoute[],
    tjAllStops: [] as BusStop[],
    tjNetworkReady: false,
    focusedTjRoute: null as FocusedTjRoute | null,
    loadingTjRoute: false,
    selectedStopId: null as string | null,
    tjStopArrivals: [] as TjStopArrival[],
    loadingTjStopArrivals: false,
    trackingLocation: false,
    refreshingLocation: false,
    userLocation: null as UserLocation | null,
    locationError: null as string | null,
    locationPanSeq: 0,
    pref: OPERATORS[0].pref,
    menuLinks: [] as MenuLink[],
    cityPopup: null as CityPopup | null,
    siteConfigPref: "",
    socket: null as Socket | null,
    connected: false,
    hasConnectedOnce: false,
    loadError: null as string | null,
    lastUpdateAt: 0,
  }),

  getters: {
    operator: (s) => OPERATORS.find((o) => o.pref === s.pref) ?? OPERATORS[0],
    selectedStop(s): BusStop | null {
      const id = s.selectedStopId?.toLowerCase();
      if (!id) return null;
      const list = s.pref === "3101" ? s.tjAllStops : s.stops;
      return list.find((st) => st.sh_id.toLowerCase() === id) ?? null;
    },
    combinedTrackingConfig: (s): CombinedTrackingConfig | null => combinedTrackingForPref(s.pref),
    hideCombinedForCurrentCity: (s): boolean =>
      Boolean(combinedTrackingForPref(s.pref) && s.hideCombinedByPref[s.pref]),
    hiddenCombinedCorridorKeys(s): Set<string> {
      const keys = new Set<string>();
      const cfg = combinedTrackingForPref(s.pref);
      if (!cfg || !s.hideCombinedByPref[s.pref]) return keys;
      for (const fallback of cfg.fallbackCodes) {
        keys.add(fallback);
        keys.add(compactCode(fallback));
      }
      for (const c of s.corridors) {
        if (!isCombinedCorridor(c, s.pref)) continue;
        const k = corridorKey(c);
        const dc = corridorCode(c);
        if (k) {
          keys.add(k);
          keys.add(compactCode(k));
        }
        if (dc) {
          keys.add(dc);
          keys.add(compactCode(dc));
        }
      }
      return keys;
    },
    liveCount(): number {
      const hidden = this.hiddenCombinedCorridorKeys;
      return Object.values(this.buses).filter((b) => {
        if (b.stale) return false;
        if (
          this.pref === "3101" &&
          !this.selectedCorridor &&
          !isTjVisibleInOverview(
            b.corridor,
            b.vehicle_type,
            this.showMainBrt,
            this.showNbrtLintas,
            this.showMikrotrans,
            this.showTransJabodetabek,
            this.showTransBandara,
            this.showRoyaltrans,
          )
        ) {
          return false;
        }
        if (hidden.size === 0 || !b.corridor) return true;
        const raw = b.corridor.trim().toUpperCase();
        const tracked = trackingCorridorKey(raw, this.pref);
        const resolved = resolveCorridorAlias(this.corridors, tracked);
        return !hidden.has(raw) && !hidden.has(tracked) && !hidden.has(resolved);
      }).length;
    },
    staleCount(): number {
      const hidden = this.hiddenCombinedCorridorKeys;
      return Object.values(this.buses).filter((b) => {
        if (!b.stale) return false;
        if (
          this.pref === "3101" &&
          !this.selectedCorridor &&
          !isTjVisibleInOverview(
            b.corridor,
            b.vehicle_type,
            this.showMainBrt,
            this.showNbrtLintas,
            this.showMikrotrans,
            this.showTransJabodetabek,
            this.showTransBandara,
            this.showRoyaltrans,
          )
        ) {
          return false;
        }
        if (hidden.size === 0 || !b.corridor) return true;
        const raw = b.corridor.trim().toUpperCase();
        const tracked = trackingCorridorKey(raw, this.pref);
        const resolved = resolveCorridorAlias(this.corridors, tracked);
        return !hidden.has(raw) && !hidden.has(tracked) && !hidden.has(resolved);
      }).length;
    },
    totalCount(): number {
      if (this.pref === "3101" && !this.selectedCorridor) {
        return Object.values(this.buses).filter((b) =>
          isTjVisibleInOverview(
            b.corridor,
            b.vehicle_type,
            this.showMainBrt,
            this.showNbrtLintas,
            this.showMikrotrans,
            this.showTransJabodetabek,
            this.showTransBandara,
            this.showRoyaltrans,
          ),
        ).length;
      }
      const hidden = this.hiddenCombinedCorridorKeys;
      if (hidden.size === 0) return Object.keys(this.buses).length;
      return Object.values(this.buses).filter((b) => {
        if (!b.corridor) return true;
        const raw = b.corridor.trim().toUpperCase();
        const tracked = trackingCorridorKey(raw, this.pref);
        const resolved = resolveCorridorAlias(this.corridors, tracked);
        return !hidden.has(raw) && !hidden.has(tracked) && !hidden.has(resolved);
      }).length;
    },
    visibleCorridors(s): Corridor[] {
      const hideCombined = this.hideCombinedForCurrentCity;
      return s.corridors
        .filter((c) => {
          if (isMergedCorridorCode(corridorCode(c), s.pref)) return false;
          if (hideCombined && isCombinedCorridor(c, s.pref)) return false;
          return true;
        })
        .sort((a, b) => {
          const oa = typeof a.sort_order === "number" ? a.sort_order : Number.MAX_SAFE_INTEGER;
          const ob = typeof b.sort_order === "number" ? b.sort_order : Number.MAX_SAFE_INTEGER;
          if (oa !== ob) return oa - ob;
          return compareCorridorCodes(corridorCode(a), corridorCode(b));
        });
    },
    corridorColors: (s): Record<string, string> => {
      const map: Record<string, string> = {};
      if (s.pref === "3101") {
        for (const r of s.tjAllRoutes) {
          const upper = r.code.trim().toUpperCase();
          if (!upper) continue;
          map[upper] = r.color;
          map[compactCode(upper)] = r.color;
        }
        return map;
      }
      for (const c of s.corridors) {
        const color = normalizeColor(c.color);
        if (!color) continue;
        const key = corridorKey(c);
        if (key) {
          map[key] = color;
          map[compactCode(key)] = color;
        }
        const normalized = corridorCode(c);
        if (normalized && !(normalized in map)) {
          map[normalized] = color;
          map[compactCode(normalized)] = color;
        }
        const idKey = c.id?.trim().toUpperCase();
        if (idKey && !(idKey in map)) {
          map[idKey] = color;
          map[compactCode(idKey)] = color;
        }
      }
      return map;
    },
    busCountsByCorridor: (s): Record<string, number> => {
      const counts: Record<string, number> = {};
      for (const b of Object.values(s.buses)) {
        if (!b.corridor) continue;
        const tracked = trackingCorridorKey(b.corridor.trim().toUpperCase(), s.pref);
        const key = resolveCorridorAlias(s.corridors, tracked);
        counts[key] = (counts[key] ?? 0) + 1;
        const compact = compactCode(key);
        if (compact !== key) {
          counts[compact] = (counts[compact] ?? 0) + 1;
        }
      }
      return counts;
    },
    stopCountsByCorridor: (s): Record<string, number> => {
      const counts: Record<string, number> = {};
      for (const stop of s.stops) {
        const seen = new Set<string>();
        for (const raw of [stop.kor, ...stop.corridors]) {
          const key = raw.trim().toUpperCase();
          if (key) seen.add(key);
        }
        for (const key of seen) {
          counts[key] = (counts[key] ?? 0) + 1;
          const compact = compactCode(key);
          if (compact !== key) {
            counts[compact] = (counts[compact] ?? 0) + 1;
          }
        }
      }
      return counts;
    },
    visibleBuses(s): Record<string, Bus> {
      if (s.pref === "3101") {
        const target = s.selectedCorridor?.trim().toUpperCase() ?? "";
        const arrivalBusIds =
          !target && s.selectedStopId && s.tjStopArrivals.length > 0
            ? new Set(s.tjStopArrivals.map((a) => a.bus_id))
            : null;
        const filtered: Record<string, Bus> = {};
        for (const [id, b] of Object.entries(s.buses)) {
          const code = b.corridor?.trim().toUpperCase() ?? "";
          if (target) {
            if (code && sameCorridorCode(code, target)) {
              filtered[id] = b;
            }
          } else if (
            arrivalBusIds?.has(id) ||
            isTjVisibleInOverview(
              b.corridor,
              b.vehicle_type,
              s.showMainBrt,
              s.showNbrtLintas,
              s.showMikrotrans,
              s.showTransJabodetabek,
              s.showTransBandara,
              s.showRoyaltrans,
            )
          ) {
            filtered[id] = b;
          }
        }
        return filtered;
      }
      const hidden = this.hiddenCombinedCorridorKeys;
      const isBusHidden = (b: Bus): boolean => {
        if (hidden.size === 0 || !b.corridor) return false;
        const raw = b.corridor.trim().toUpperCase();
        const tracked = trackingCorridorKey(raw, s.pref);
        const resolved = resolveCorridorAlias(s.corridors, tracked);
        return hidden.has(raw) || hidden.has(tracked) || hidden.has(resolved);
      };
      if (!s.selectedCorridor) {
        if (hidden.size === 0) return s.buses;
        const filtered: Record<string, Bus> = {};
        for (const [id, b] of Object.entries(s.buses)) {
          if (!isBusHidden(b)) filtered[id] = b;
        }
        return filtered;
      }
      const target = s.selectedCorridor;
      const filtered: Record<string, Bus> = {};
      for (const [id, b] of Object.entries(s.buses)) {
        if (isBusHidden(b)) continue;
        const rawCode = b.corridor?.trim().toUpperCase();
        const tracked = rawCode ? trackingCorridorKey(rawCode, s.pref) : undefined;
        const code = tracked ? resolveCorridorAlias(s.corridors, tracked) : undefined;
        if (code && sameCorridorCode(code, target)) {
          filtered[id] = b;
        }
      }
      return filtered;
    },
    visibleStops(s): BusStop[] {
      if (s.pref === "3101") {
        const target = s.selectedCorridor?.trim().toUpperCase() ?? "";
        if (target) {
          if (s.focusedTjRoute && sameCorridorCode(s.focusedTjRoute.code, target)) {
            return enrichTjStops(s.focusedTjRoute.stops, s.tjAllStops);
          }
          return s.tjAllStops.filter((st) =>
            st.corridors.some((c) => sameCorridorCode(c, target)),
          );
        }
        return s.tjAllStops.filter((st) => {
          if (s.selectedStopId && st.sh_id === s.selectedStopId) return true;
          return st.corridors.some((c) =>
            isTjVisibleInOverview(
              c,
              undefined,
              s.showMainBrt,
              s.showNbrtLintas,
              s.showMikrotrans,
              s.showTransJabodetabek,
              s.showTransBandara,
              s.showRoyaltrans,
            ),
          );
        });
      }
      const cfg = this.combinedTrackingConfig;
      const hidden = this.hiddenCombinedCorridorKeys;
      if (!s.selectedCorridor) {
        if (hidden.size === 0) return s.stops;
        return s.stops.filter((stop) => {
          if (cfg && stop.sh_id.startsWith(cfg.stopPrefix)) return false;
          if (stop.corridors.length === 0) return true;
          return stop.corridors.some((raw) => {
            const code = raw.trim().toUpperCase();
            const canonical = resolveCorridorAlias(s.corridors, code);
            return !hidden.has(code) && !hidden.has(canonical);
          });
        });
      }
      const target = s.selectedCorridor;
      const corridor = findCorridorByCode(s.corridors, target);
      if (hidden.size > 0) {
        const targetCanonical = resolveCorridorAlias(s.corridors, target.trim().toUpperCase());
        if (
          hidden.has(target.trim().toUpperCase()) ||
          hidden.has(targetCanonical) ||
          (corridor && isCombinedCorridor(corridor, s.pref))
        ) {
          return [];
        }
      }
      const displayCode = corridor ? corridorCode(corridor) : "";
      const hasUniqueDisplay =
        Boolean(displayCode) &&
        s.corridors.filter((c) => sameCorridorCode(corridorCode(c), displayCode)).length === 1;
      const matchCode = (raw: string) =>
        sameCorridorCode(raw, target) || (hasUniqueDisplay && sameCorridorCode(raw, displayCode));
      const corridorStops = s.stops.filter(
        (stop) => matchCode(stop.kor) || stop.corridors.some((code) => matchCode(code)),
      );
      const cachedA = s.legStops[`${target}|a`];
      const legA =
        cachedA && cachedA.length > 0
          ? cachedA
          : normalizeLegStops(
              target,
              "a",
              fallbackLegStops(corridorStops, corridor, "a"),
              s.pref,
            );
      const twoDir = !corridor || corridorHasTwoDirections(corridor);
      const cachedB = twoDir ? s.legStops[`${target}|b`] : undefined;
      const legB = twoDir
        ? cachedB && cachedB.length > 0
          ? cachedB
          : normalizeLegStops(
              target,
              "b",
              fallbackLegStops(corridorStops, corridor, "b"),
              s.pref,
            )
        : [];
      const customA = Boolean(s.customOrderLegs[`${target}|a`]);
      const customB = Boolean(s.customOrderLegs[`${target}|b`]);
      if (customA && (!twoDir || customB)) {
        return mergeCombinedStops(legA, legB, [], customA, customB);
      }
      const existingIds = new Set<string>();
      for (const st of legA) existingIds.add(st.sh_id);
      for (const st of legB) existingIds.add(st.sh_id);
      const missing = corridorStops.filter((stop) => !existingIds.has(stop.sh_id));
      if (missing.length > 0 && corridor) {
        const extraA: BusStop[] = [];
        const extraB: BusStop[] = [];
        const unassigned: BusStop[] = [];
        const lineA = corridorLegPoints(corridor, "a");
        const lineB = twoDir ? corridorLegPoints(corridor, "b") : [];
        for (const stop of missing) {
          if (!twoDir) {
            if (!customA) extraA.push(stop);
            continue;
          }
          const forced = resolveStopDirectionForCorridor(stop, corridor);
          if (forced === "a") {
            if (!customA) extraA.push(stop);
          } else if (forced === "b") {
            if (!customB) extraB.push(stop);
          } else if (lineA.length >= 2 && lineB.length >= 2) {
            const dA = projectStopToLine(stop.lat, stop.lng, lineA).dist;
            const dB = projectStopToLine(stop.lat, stop.lng, lineB).dist;
            if (dA <= dB) {
              if (!customA) extraA.push(stop);
            } else if (!customB) {
              extraB.push(stop);
            }
          } else if (!customA && !customB) {
            unassigned.push(stop);
          }
        }
        const finalLegA = customA ? legA : insertStopsAlongPolyline(legA, extraA, corridor, "a");
        const finalLegB = twoDir
          ? customB
            ? legB
            : insertStopsAlongPolyline(legB, extraB, corridor, "b")
          : [];
        return mergeCombinedStops(finalLegA, finalLegB, unassigned, customA, customB);
      }
      if (missing.length > 0) {
        return mergeCombinedStops(legA, legB, missing, customA, customB);
      }
      return mergeCombinedStops(legA, legB, [], customA, customB);
    },
    corridorLines(s): CorridorLine[] {
      const hideCombined = this.hideCombinedForCurrentCity;
      const lines: CorridorLine[] = [];
      for (const c of s.corridors) {
        const code = corridorKey(c);
        const displayCode = corridorCode(c);
        if (isMergedCorridorCode(code, s.pref) || isMergedCorridorCode(displayCode, s.pref)) {
          continue;
        }
        if (hideCombined && isCombinedCorridor(c, s.pref)) {
          continue;
        }
        const segments = [corridorLegPoints(c, "a"), corridorLegPoints(c, "b")].filter(
          (seg) => seg.length >= 2,
        );
        if (segments.length === 0) continue;
        lines.push({
          code,
          name: corridorDisplayName(c),
          via: corridorDisplayVia(c),
          color: normalizeColor(c.color) ?? "#0284c7",
          segments,
        });
      }
      return lines;
    },
    visibleCorridorLines(): CorridorLine[] {
      if (this.pref === "3101") {
        const target = this.selectedCorridor?.trim().toUpperCase() ?? "";
        if (target) {
          if (
            this.focusedTjRoute &&
            sameCorridorCode(this.focusedTjRoute.code, target) &&
            this.focusedTjRoute.segments.length > 0
          ) {
            return [tjRouteToCorridorLine(this.focusedTjRoute)];
          }
          const summary = this.tjAllRoutes.find(
            (r) => sameCorridorCode(r.code, target) && r.segments.length > 0,
          );
          return summary ? [tjRouteToCorridorLine(summary)] : [];
        }
        const baseRoutes = this.tjAllRoutes.filter(
          (r) =>
            r.segments.length > 0 &&
            isTjVisibleInOverview(
              r.code,
              r.desc,
              this.showMainBrt,
              this.showNbrtLintas,
              this.showMikrotrans,
              this.showTransJabodetabek,
              this.showTransBandara,
              this.showRoyaltrans,
            ),
        );
        const others: CorridorLine[] = [];
        const mainBrt: CorridorLine[] = [];
        for (let i = baseRoutes.length - 1; i >= 0; i--) {
          const route = baseRoutes[i];
          if (TJ_BRT_CORE_SET.has(route.code)) {
            mainBrt.push(tjRouteToCorridorLine(route));
          } else {
            others.push(tjRouteToCorridorLine(route));
          }
        }
        return [...others, ...mainBrt];
      }
      const lines: CorridorLine[] = this.corridorLines;
      if (!this.selectedCorridor) {
        return lines;
      }
      const corridor = findCorridorByCode(this.corridors, this.selectedCorridor);
      if (!corridor) return [];
      if (this.hideCombinedForCurrentCity && isCombinedCorridor(corridor, this.pref)) {
        return [];
      }
      const segA = corridorLegPoints(corridor, "a");
      const segB = corridorLegPoints(corridor, "b");
      const segments = [segA, segB].filter((seg) => seg.length >= 2);
      if (segments.length === 0) return [];
      return [
        {
          code: corridorCode(corridor),
          name: corridorDisplayName(corridor),
          via: corridorDisplayVia(corridor),
          color: normalizeColor(corridor.color) ?? "#0284c7",
          segments,
        },
      ];
    },
  },

  actions: {
    syncCityCache(pref: string) {
      if (this.corridors.length > 0 && this.stops.length > 0) {
        cityCache.set(pref, {
          corridors: this.corridors,
          corridorGroups: this.corridorGroups,
          stops: this.stops,
          legStops: this.legStops,
        });
        writeStoredCity(pref, this.corridors, this.stops, this.corridorGroups);
      }
    },

    async fetchCorridors() {
      const targetPref = this.pref;
      if (this.corridors.length === 0) {
        this.loadingCorridors = true;
      }
      try {
        const resp = await fetch(
          apiUrl(`/api/corridors?pref=${encodeURIComponent(targetPref)}`),
          { cache: "no-store" },
        );
        if (!resp.ok) {
          if (this.pref === targetPref && this.corridors.length === 0) {
            this.loadError = "Gagal memuat data rute. Periksa koneksi lalu coba lagi.";
          }
          return;
        }
        const json = await resp.json();
        if (this.pref !== targetPref) return;
        if (!Array.isArray(json?.data)) {
          if (this.corridors.length === 0) {
            this.loadError = "Gagal memuat data rute. Periksa koneksi lalu coba lagi.";
          }
          return;
        }
        const rows = json.data as Corridor[];
        this.corridors = rows.map((c) => markRaw({ ...c, pref: c.pref || targetPref }));
        this.corridorGroups = Array.isArray(json?.corridor_groups)
          ? (json.corridor_groups as unknown[]).map((g) => String(g ?? "").trim()).filter(Boolean)
          : [];
        this.loadError = null;
        this.syncCityCache(targetPref);
        if (this.selectedCorridor) {
          const target = this.selectedCorridor;
          const found = findCorridorByCode(this.corridors, target);
          void this.fetchLegStops(target, "a");
          if (!found || corridorHasTwoDirections(found)) {
            void this.fetchLegStops(target, "b");
          }
        }
      } catch {
        if (this.pref === targetPref && this.corridors.length === 0) {
          this.loadError = "Gagal memuat data rute. Periksa koneksi lalu coba lagi.";
        }
      } finally {
        if (this.pref === targetPref) {
          this.loadingCorridors = false;
        }
      }
    },

    async fetchStops() {
      const targetPref = this.pref;
      try {
        const resp = await fetch(apiUrl(`/api/routes?pref=${encodeURIComponent(targetPref)}`), {
          cache: "no-store",
        });
        if (!resp.ok) return;
        const json = await resp.json();
        if (this.pref !== targetPref || !Array.isArray(json?.data)) return;
        const rows = json.data as RawStop[];
        this.stops = buildNormalizedStops(rows, targetPref);
        this.syncCityCache(targetPref);
      } catch {
      }
    },

    retryLoadCity() {
      this.loadError = null;
      void this.fetchCorridors();
      void this.fetchStops();
      void this.fetchSiteConfig(this.pref);
    },

    async fetchSiteConfig(pref?: string) {
      const targetPref = pref ?? this.pref;
      try {
        const resp = await fetch(
          apiUrl(`/api/site-config?pref=${encodeURIComponent(targetPref)}`),
          {
            cache: "no-store",
          },
        );
        if (!resp.ok) return;
        const json = await resp.json();
        this.menuLinks = Array.isArray(json.menu_links) ? (json.menu_links as MenuLink[]) : [];
        if (this.pref === targetPref) {
          const rawPopup = json.welcome_popup;
          this.cityPopup =
            rawPopup && typeof rawPopup === "object"
              ? {
                  enabled: Boolean(rawPopup.enabled),
                  title: String(rawPopup.title ?? ""),
                  text: String(rawPopup.text ?? ""),
                  image_url: String(rawPopup.image_url ?? ""),
                }
              : null;
          this.siteConfigPref = targetPref;
        }
      } catch {
      }
    },

    async invalidateCity(pref: string, broadcast = true) {
      cityCache.delete(pref);
      if (typeof localStorage !== "undefined") {
        try {
          localStorage.removeItem(`${CITY_STORAGE_PREFIX}${pref}`);
        } catch {
        }
      }
      if (typeof sessionStorage !== "undefined") {
        try {
          sessionStorage.removeItem(`${CITY_STORAGE_PREFIX}${pref}`);
        } catch {
        }
      }
      if (broadcast && typeof BroadcastChannel !== "undefined") {
        try {
          const ch = new BroadcastChannel(ADMIN_SYNC_CHANNEL);
          ch.postMessage({ pref });
          ch.close();
        } catch {
        }
      }
      if (this.pref === pref) {
        this.legStops = {};
        this.customOrderLegs = {};
        this.loadedPref = pref;
        await Promise.all([this.fetchCorridors(), this.fetchStops(), this.fetchSiteConfig(pref)]);
      } else {
        if (this.loadedPref === pref) {
          this.loadedPref = null;
        }
        void this.fetchSiteConfig(this.pref);
      }
    },

    async fetchLegStops(code: string, dir: Direction) {
      const targetPref = this.pref;
      const key = `${code}|${dir}`;
      const fetchKey = `${targetPref}|${key}`;
      if (this.legStops[key] || fetchingLegs.has(fetchKey)) return;
      const corridor = findCorridorByCode(this.corridors, code);
      if (!corridor?.origin || !corridor?.toward) return;
      if (dir === "b" && !corridorHasTwoDirections(corridor)) return;

      const wantOrigin = dir === "a" ? corridor.origin : corridor.toward;
      const wantToward = dir === "a" ? corridor.toward : corridor.origin;
      const fallbackColor = normalizeColor(corridor.color) ?? "#64748b";
      fetchingLegs.add(fetchKey);
      this.loadingLegs[key] = true;
      try {
        const params = new URLSearchParams({
          pref: targetPref,
          kor: corridorKey(corridor),
          origin: wantOrigin,
          toward: wantToward,
        });
        const resp = await fetch(apiUrl(`/api/route-corridor?${params.toString()}`));
        if (!resp.ok) return;
        const json = await resp.json();
        if (this.pref !== targetPref) return;
        const rows = (json.data ?? []) as RawStop[];
        if (!Array.isArray(rows) || rows.length === 0) return;
        if (json.custom_order === true) {
          const customStops: BusStop[] = [];
          for (const r of rows) {
            const stop = normalizeStopRow(r, targetPref, code, fallbackColor);
            if (stop) customStops.push(stop);
          }
          if (customStops.length > 0 && this.pref === targetPref) {
            this.customOrderLegs[key] = true;
            this.legStops[key] = customStops;
          }
          return;
        }
        this.customOrderLegs[key] = false;
        const baseStops: BusStop[] = [];
        const injectedStops: BusStop[] = [];
        for (const r of rows) {
          const stop = normalizeStopRow(r, targetPref, code, fallbackColor);
          if (!stop) continue;
          if (r.added_override || stop.sh_id.startsWith("custom-")) {
            injectedStops.push(stop);
          } else {
            baseStops.push(stop);
          }
        }
        const ordered = insertStopsAlongPolyline(baseStops, injectedStops, corridor, dir);
        if (ordered.length > 0 && this.pref === targetPref) {
          this.legStops[key] = normalizeLegStops(code, dir, ordered, targetPref);
        }
      } catch {
      } finally {
        fetchingLegs.delete(fetchKey);
        if (this.pref === targetPref) {
          delete this.loadingLegs[key];
        }
      }
    },

    selectCorridor(code: string | null) {
      if (code === null) {
        this.selectedCorridor = null;
        return;
      }
      const norm = resolveCorridorAlias(this.corridors, code.trim().toUpperCase());
      this.selectedCorridor = this.selectedCorridor === norm ? null : norm;
    },

    setSelectedCorridor(code: string | null) {
      if (this.pref === "3101") {
        if (code === null) {
          this.selectedCorridor = null;
          this.focusedTjRoute = null;
          return;
        }
        const norm = normalizeTjSearchCode(code);
        if (this.selectedCorridor !== norm) {
          this.selectedCorridor = norm;
        }
        void this.loadTjRoute(norm, undefined, { toggle: false });
        return;
      }
      if (code === null) {
        this.selectedCorridor = null;
        return;
      }
      const tracked = trackingCorridorKey(code.trim().toUpperCase(), this.pref);
      const norm = (tracked ? resolveCorridorAlias(this.corridors, tracked) : "") || null;
      if (this.selectedCorridor !== norm) {
        this.selectedCorridor = norm;
      }
      if (norm) {
        const corridor = findCorridorByCode(this.corridors, norm);
        void this.fetchLegStops(norm, "a");
        if (!corridor || corridorHasTwoDirections(corridor)) {
          void this.fetchLegStops(norm, "b");
        }
      }
    },

    connectLive() {
      if (this.socket) return;
      const socket = io(SOCKET_BASE, {
        path: "/socket.io",
        transports: ["websocket", "polling"],
        reconnection: true,
        reconnectionAttempts: Infinity,
        reconnectionDelay: 1000,
        reconnectionDelayMax: 15000,
      });
      this.socket = socket;

      socket.on("connect", () => {
        this.connected = true;
        this.hasConnectedOnce = true;
        socket.emit("subscribe", this.pref);
      });
      socket.on("disconnect", () => {
        this.connected = false;
      });

      const refreshLiveState = () => {
        if (this.socket?.connected) {
          this.socket.emit("subscribe", this.pref);
        } else {
          this.socket?.connect();
        }
        if (this.loadError || this.corridors.length === 0) {
          this.retryLoadCity();
        }
      };

      if (typeof document !== "undefined" && !visibilityHandler) {
        visibilityHandler = () => {
          if (document.visibilityState === "visible") {
            refreshLiveState();
            this.busesVersion++;
          }
        };
        document.addEventListener("visibilitychange", visibilityHandler);
      }
      if (typeof window !== "undefined" && !onlineHandler) {
        onlineHandler = () => {
          refreshLiveState();
        };
        window.addEventListener("online", onlineHandler);
      }

      socket.on("snapshot", (list: Omit<Bus, "receivedAt">[]) => {
        const now = Date.now();
        const next: Record<string, Bus> = {};
        for (const b of list) {
          if (b.pref === this.pref && b.fix_age_s <= DROP_AFTER_S) {
            next[b.id] = markRaw({ ...b, receivedAt: now });
          }
        }
        this.buses = next;
        this.busesVersion++;
        this.lastUpdateAt = now;
      });
      socket.on("buses_batch", (list: Omit<Bus, "receivedAt">[]) => {
        if (!Array.isArray(list) || list.length === 0) return;
        const now = Date.now();
        let changed = false;
        for (const b of list) {
          if (b.pref !== this.pref) continue;
          changed = true;
          if (b.fix_age_s > DROP_AFTER_S) {
            delete this.buses[b.id];
          } else {
            this.buses[b.id] = markRaw({ ...b, receivedAt: now });
          }
        }
        if (changed) {
          if (typeof document === "undefined" || document.visibilityState !== "hidden") {
            this.busesVersion++;
          }
          this.lastUpdateAt = now;
        }
      });
      socket.on("bus", (b: Omit<Bus, "receivedAt">) => {
        if (b.pref !== this.pref) return;
        const isVisible =
          typeof document === "undefined" || document.visibilityState !== "hidden";
        if (b.fix_age_s > DROP_AFTER_S) {
          if (b.id in this.buses) {
            delete this.buses[b.id];
            if (isVisible) this.busesVersion++;
          }
          return;
        }
        const now = Date.now();
        this.buses[b.id] = markRaw({ ...b, receivedAt: now });
        if (isVisible) this.busesVersion++;
        this.lastUpdateAt = now;
      });

      pruneTimer = setInterval(() => this.prune(), 10_000);
      if (typeof BroadcastChannel !== "undefined" && !syncChannel) {
        syncChannel = new BroadcastChannel(ADMIN_SYNC_CHANNEL);
        syncChannel.onmessage = (ev: MessageEvent<{ pref?: string }>) => {
          const updatedPref = ev.data?.pref;
          if (typeof updatedPref === "string" && updatedPref) {
            void this.invalidateCity(updatedPref, false);
          }
        };
      }
    },

    prefetchCity(pref: string) {
      if (pref === "3101") {
        void this.fetchTjNetwork();
        return;
      }
      if (this.pref === pref && this.loadedPref === pref) return;
      if (!cityCache.has(pref)) {
        const stored = readStoredCity(pref);
        if (stored) {
          cityCache.set(pref, {
            corridors: stored.corridors,
            corridorGroups: stored.corridorGroups,
            stops: stored.stops,
            legStops: {},
          });
        }
      }
      if (prefetchingCities.has(pref)) return;
      prefetchingCities.add(pref);
      void Promise.all([
        fetch(apiUrl(`/api/corridors?pref=${encodeURIComponent(pref)}`), { cache: "no-store" }).then(
          (r) => (r.ok ? r.json() : null),
        ),
        fetch(apiUrl(`/api/routes?pref=${encodeURIComponent(pref)}`), { cache: "no-store" }).then(
          (r) => (r.ok ? r.json() : null),
        ),
      ])
        .then(([cJson, sJson]) => {
          const cRows = (cJson?.data ?? []) as Corridor[];
          const sRows = (sJson?.data ?? []) as RawStop[];
          if (!Array.isArray(cRows) || !Array.isArray(sRows) || cRows.length === 0 || sRows.length === 0) {
            return;
          }
          const corridors = cRows.map((c) => markRaw({ ...c, pref: c.pref || pref }));
          const corridorGroups = Array.isArray(cJson?.corridor_groups)
            ? (cJson.corridor_groups as unknown[]).map((g) => String(g ?? "").trim()).filter(Boolean)
            : [];
          const stops = buildNormalizedStops(sRows, pref);
          cityCache.set(pref, { corridors, corridorGroups, stops, legStops: {} });
          writeStoredCity(pref, corridors, stops, corridorGroups);
          if (this.pref === pref && (this.corridors.length === 0 || this.stops.length === 0)) {
            this.corridors = corridors;
            this.corridorGroups = corridorGroups;
            this.stops = stops;
            this.loadingCorridors = false;
            this.loadedPref = pref;
          }
        })
        .catch(() => {})
        .finally(() => {
          prefetchingCities.delete(pref);
        });
    },

    loadCity(pref: string) {
      if (pref !== this.pref) {
        if (this.corridors.length > 0 && this.stops.length > 0 && this.pref !== "3101") {
          cityCache.set(this.pref, {
            corridors: this.corridors,
            corridorGroups: this.corridorGroups,
            stops: this.stops,
            legStops: this.legStops,
          });
        }
        this.pref = pref;
        this.cityPopup = null;
        this.siteConfigPref = "";
        this.loadError = null;
        this.buses = {};
        this.busesVersion++;
        this.loadingLegs = {};
        this.selectedCorridor = null;
        this.selectedStopId = null;
        this.tjStopArrivals = [];
        this.loadingTjStopArrivals = false;
        cancelTjNetworkPoll();
        this.focusedTjRoute = null;
        this.loadingTjRoute = false;
        this.socket?.emit("subscribe", pref);
        if (pref === "3101") {
          this.corridors = buildTjBrtCorridors(this.tjAllRoutes);
          this.corridorGroups = [];
          this.stops = this.tjAllStops;
          this.legStops = {};
          this.customOrderLegs = {};
          this.loadingCorridors = this.corridors.length === 0 && !this.tjNetworkReady;
          this.loadedPref = pref;
          void this.fetchSiteConfig(pref);
          void this.fetchTjNetwork();
          return;
        }
        const memCached = cityCache.get(pref);
        if (memCached) {
          this.corridors = memCached.corridors;
          this.corridorGroups = memCached.corridorGroups;
          this.stops = memCached.stops;
          this.legStops = memCached.legStops;
          this.loadingCorridors = false;
          this.loadedPref = pref;
          void this.fetchCorridors();
          void this.fetchStops();
          void this.fetchSiteConfig(pref);
          return;
        }
        this.corridors = [];
        this.corridorGroups = [];
        this.stops = [];
        this.legStops = {};
        this.customOrderLegs = {};
      }
      if (this.siteConfigPref !== pref) {
        void this.fetchSiteConfig(pref);
      }
      if (pref === "3101") {
        if (this.corridors.length === 0 && this.tjAllRoutes.length > 0) {
          this.corridors = buildTjBrtCorridors(this.tjAllRoutes);
          this.stops = this.tjAllStops;
        }
        this.loadingCorridors = this.corridors.length === 0 && !this.tjNetworkReady;
        this.loadedPref = pref;
        void this.fetchTjNetwork();
        return;
      }
      if (this.loadedPref !== pref) {
        const stored = readStoredCity(pref);
        if (stored) {
          this.corridors = stored.corridors;
          this.corridorGroups = stored.corridorGroups;
          this.stops = stored.stops;
          this.loadingCorridors = false;
          cityCache.set(pref, {
            corridors: stored.corridors,
            corridorGroups: stored.corridorGroups,
            stops: stored.stops,
            legStops: this.legStops,
          });
        }
        this.loadedPref = pref;
        void this.fetchCorridors();
        void this.fetchStops();
      }
    },

    setPref(pref: string) {
      this.loadCity(pref);
    },

    prune() {
      const now = Date.now();
      let changed = false;
      for (const [id, b] of Object.entries(this.buses)) {
        const elapsed = (now - b.receivedAt) / 1000;
        const age = b.fix_age_s + elapsed;
        if (age > DROP_AFTER_S) {
          delete this.buses[id];
          changed = true;
          continue;
        }
        const nextAge = Math.floor(age);
        const isStationary = b.speed != null && Math.round(b.speed) === 0;
        const nextStopped = isStationary ? Math.floor((b.stopped_s ?? 0) + elapsed) : 0;
        const staleDue =
          age > STALE_AFTER_S &&
          (!b.stale || Math.floor(nextAge / 60) !== Math.floor(b.fix_age_s / 60));
        const parkedTransition =
          isStationary && (b.stopped_s ?? 0) < PARKED_AFTER_S && nextStopped >= PARKED_AFTER_S;
        if (staleDue || parkedTransition) {
          this.buses[id] = markRaw({
            ...b,
            stale: age > STALE_AFTER_S,
            fix_age_s: nextAge,
            stopped_s: nextStopped,
            receivedAt: now,
          });
          changed = true;
        }
      }
      if (changed) this.busesVersion++;
    },

    locateUser() {
      if (typeof navigator === "undefined" || !("geolocation" in navigator)) {
        this.locationError = "Lokasi tidak didukung di browser ini";
        return;
      }
      if (this.trackingLocation) {
        this.locationError = null;
        this.refreshingLocation = true;
        if (this.userLocation) {
          this.locationPanSeq++;
        }
        navigator.geolocation.getCurrentPosition(
          (pos) => {
            this.userLocation = {
              lat: pos.coords.latitude,
              lng: pos.coords.longitude,
              accuracy: pos.coords.accuracy,
            };
            this.refreshingLocation = false;
            this.locationError = null;
            this.locationPanSeq++;
          },
          (err) => {
            this.refreshingLocation = false;
            if (err.code === 1) {
              this.stopLocation();
            }
            this.locationError = geolocationErrorMessage(err.code);
          },
          { enableHighAccuracy: true, maximumAge: 0, timeout: 15000 },
        );
        return;
      }
      this.trackingLocation = true;
      this.refreshingLocation = true;
      this.locationError = null;
      shouldPanToUser = true;
      geoWatchId = navigator.geolocation.watchPosition(
        (pos) => {
          this.userLocation = {
            lat: pos.coords.latitude,
            lng: pos.coords.longitude,
            accuracy: pos.coords.accuracy,
          };
          this.refreshingLocation = false;
          this.locationError = null;
          if (shouldPanToUser) {
            shouldPanToUser = false;
            this.locationPanSeq++;
          }
        },
        (err) => {
          this.stopLocation();
          this.locationError = geolocationErrorMessage(err.code);
        },
        { enableHighAccuracy: true, maximumAge: 5000, timeout: 15000 },
      );
    },

    stopLocation() {
      if (geoWatchId !== null && typeof navigator !== "undefined" && "geolocation" in navigator) {
        navigator.geolocation.clearWatch(geoWatchId);
      }
      geoWatchId = null;
      shouldPanToUser = false;
      this.trackingLocation = false;
      this.refreshingLocation = false;
      this.userLocation = null;
      this.locationError = null;
    },

    toggleShowMainBrt() {
      this.showMainBrt = !this.showMainBrt;
      saveBoolStorage(SHOW_MAIN_BRT_STORAGE_KEY, this.showMainBrt);
      this.busesVersion++;
    },

    toggleShowNbrtLintas() {
      this.showNbrtLintas = !this.showNbrtLintas;
      saveBoolStorage(SHOW_NBRT_LINTAS_STORAGE_KEY, this.showNbrtLintas);
      this.busesVersion++;
    },

    toggleShowMikrotrans() {
      this.showMikrotrans = !this.showMikrotrans;
      saveBoolStorage(SHOW_MIKROTRANS_STORAGE_KEY, this.showMikrotrans);
      this.busesVersion++;
    },

    toggleShowTransJabodetabek() {
      this.showTransJabodetabek = !this.showTransJabodetabek;
      saveBoolStorage(SHOW_TRANSJABODETABEK_STORAGE_KEY, this.showTransJabodetabek);
      this.busesVersion++;
    },

    toggleShowTransBandara() {
      this.showTransBandara = !this.showTransBandara;
      saveBoolStorage(SHOW_TRANSBANDARA_STORAGE_KEY, this.showTransBandara);
      this.busesVersion++;
    },

    toggleShowRoyaltrans() {
      this.showRoyaltrans = !this.showRoyaltrans;
      saveBoolStorage(SHOW_ROYALTRANS_STORAGE_KEY, this.showRoyaltrans);
      this.busesVersion++;
    },

    toggleShowRouteLines() {
      this.showRouteLines = !this.showRouteLines;
      saveBoolStorage(SHOW_ROUTE_LINES_STORAGE_KEY, this.showRouteLines);
    },

    async fetchTjNetwork(force = false) {
      if (!force && this.tjNetworkReady && this.tjAllRoutes.length > 0) return;
      if (!force && tjNetworkLastFetchMs > 0 && Date.now() - tjNetworkLastFetchMs < 4000) return;
      if (tjNetworkPromise) return tjNetworkPromise;
      tjNetworkLastFetchMs = Date.now();
      tjNetworkPromise = (async () => {
        try {
          const resp = await fetch(apiUrl("/api/network?pref=3101"), {
            cache: force ? "no-store" : "no-cache",
          });
          if (!resp.ok) {
            if (resp.status === 429) {
              cancelTjNetworkPoll();
            }
            return;
          }
          const json = await resp.json();
          const updatedAt = typeof json?.updated_at === "number" ? json.updated_at : 0;
          const ready = Boolean(json?.ready);
          const changed =
            this.tjAllStops.length === 0 ||
            updatedAt === 0 ||
            updatedAt !== tjNetworkUpdatedAt ||
            (ready && !this.tjNetworkReady);

          if (changed) {
            const rawRoutes = Array.isArray(json?.routes) ? (json.routes as unknown[]) : [];
            const routes: FocusedTjRoute[] = [];
            for (const row of rawRoutes) {
              const rawCode =
                row && typeof row === "object"
                  ? String((row as Record<string, unknown>).code ?? "")
                  : "";
              const parsed = parseTjRoutePayload(row, rawCode);
              if (parsed) routes.push(parsed);
            }
            const stops = parseTjNetworkStops(json?.stops);
            tjNetworkUpdatedAt = updatedAt;
            this.tjAllRoutes = routes;
            this.tjAllStops = stops;
            this.tjNetworkReady = ready;
            if (this.pref === "3101") {
              this.corridors = buildTjBrtCorridors(routes);
              this.stops = stops;
              this.loadingCorridors = !ready && this.corridors.length === 0;
            }
            this.busesVersion++;
          } else {
            this.tjNetworkReady = ready;
            if (this.pref === "3101" && this.loadingCorridors && (ready || this.corridors.length > 0)) {
              this.loadingCorridors = false;
            }
          }

          cancelTjNetworkPoll();
          if (!ready && this.pref === "3101" && tjNetworkPollAttempts < 6) {
            tjNetworkPollAttempts++;
            tjNetworkPollTimer = setTimeout(() => {
              tjNetworkPollTimer = null;
              if (this.pref === "3101" && !this.tjNetworkReady) {
                void this.fetchTjNetwork(true);
              }
            }, 5000);
          } else if (ready) {
            tjNetworkPollAttempts = 0;
          }
        } catch {
        } finally {
          tjNetworkPromise = null;
        }
      })();
      return tjNetworkPromise;
    },

    clearTjRoute() {
      this.focusedTjRoute = null;
      this.busesVersion++;
    },

    setSelectedStop(stopId: string | null) {
      const next = stopId ? stopId.trim().toLowerCase() : null;
      if (this.selectedStopId === next) {
        if (next && this.pref === "3101" && this.tjStopArrivals.length === 0) {
          void this.fetchTjStopArrivals(next);
        }
        return;
      }
      this.selectedStopId = next;
      this.tjStopArrivals = [];
      if (next && this.pref === "3101") {
        void this.fetchTjStopArrivals(next);
      }
    },

    async fetchTjStopArrivals(stopId: string) {
      const id = stopId.trim().toLowerCase();
      if (!id || this.pref !== "3101") return;
      if (this.tjStopArrivals.length === 0) {
        this.loadingTjStopArrivals = true;
      }
      try {
        const resp = await fetch(
          apiUrl(`/api/stop-arrivals?pref=3101&stop_id=${encodeURIComponent(id)}`),
          {
            cache: "no-store",
          },
        );
        if (!resp.ok || this.pref !== "3101" || this.selectedStopId !== id) return;
        const json = await resp.json();
        const rows = (Array.isArray(json?.data) ? (json.data as TjStopArrival[]) : []).filter(
          (r) => Number.isFinite(r.eta_minutes) && r.eta_minutes <= 20,
        );
        if (this.pref === "3101" && this.selectedStopId === id) {
          this.tjStopArrivals = rows;
        }
      } catch {
      } finally {
        if (this.selectedStopId === id) {
          this.loadingTjStopArrivals = false;
        }
      }
    },

    async loadTjRoute(routeCode: string, fallbackColor?: string, opts?: { toggle?: boolean }) {
      const norm = normalizeTjSearchCode(routeCode);
      if (!norm) return;
      const toggle = opts?.toggle ?? true;
      if (this.focusedTjRoute && sameCorridorCode(this.focusedTjRoute.code, norm)) {
        if (toggle) {
          this.focusedTjRoute = null;
          this.busesVersion++;
        }
        return;
      }
      const cached = tjRouteCache.get(norm);
      if (cached) {
        this.focusedTjRoute = cached;
        this.busesVersion++;
        return;
      }
      this.loadingTjRoute = true;
      try {
        const resp = await fetch(
          apiUrl(`/api/route-detail?pref=3101&code=${encodeURIComponent(norm)}`),
        );
        if (!resp.ok || this.pref !== "3101") return;
        const json = await resp.json();
        const parsed = parseTjRoutePayload(json?.data, norm, fallbackColor);
        if (!parsed || this.pref !== "3101") return;
        tjRouteCache.set(parsed.code, parsed);
        tjRouteCache.set(norm, parsed);
        this.focusedTjRoute = parsed;
        this.busesVersion++;
      } catch {
      } finally {
        this.loadingTjRoute = false;
      }
    },

    toggleHideCombined(pref?: string) {
      const targetPref = pref ?? this.pref;
      if (!combinedTrackingForPref(targetPref)) return;
      this.hideCombinedByPref = {
        ...this.hideCombinedByPref,
        [targetPref]: !this.hideCombinedByPref[targetPref],
      };
      saveHideCombinedByPref(this.hideCombinedByPref);
      this.busesVersion++;
    },

    disconnectLive() {
      cancelTjNetworkPoll();
      if (pruneTimer) clearInterval(pruneTimer);
      pruneTimer = null;
      syncChannel?.close();
      syncChannel = null;
      if (typeof document !== "undefined" && visibilityHandler) {
        document.removeEventListener("visibilitychange", visibilityHandler);
        visibilityHandler = null;
      }
      if (typeof window !== "undefined" && onlineHandler) {
        window.removeEventListener("online", onlineHandler);
        onlineHandler = null;
      }
      this.stopLocation();
      this.socket?.disconnect();
      this.socket = null;
      this.connected = false;
    },
  },
});

if (import.meta.hot) {
  import.meta.hot.accept(acceptHMRUpdate(useBusStore, import.meta.hot));
}
