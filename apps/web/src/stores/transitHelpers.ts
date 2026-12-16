export type Direction = "a" | "b";

export interface UserLocation {
  lat: number;
  lng: number;
  accuracy: number;
}

export interface MenuLink {
  enabled: boolean;
  label: string;
  url: string;
}

export interface CityPopup {
  enabled: boolean;
  title: string;
  text: string;
  image_url: string;
}

export interface Bus {
  id: string;
  pref: string;
  name: string | null;
  plate: string | null;
  lat: number;
  lng: number;
  heading: number | null;
  speed: number | null;
  corridor: string | null;
  toward: string | null;
  next_halte: string | null;
  prev_halte: string | null;
  passengers: number | null;
  fix_age_s: number;
  stale: boolean;
  route_name?: string | null;
  vehicle_type?: string | null;
  color?: string | null;
  stopped_s?: number;
  receivedAt: number;
}

export interface Corridor {
  id: string;
  kor?: string;
  kode?: string;
  corridor?: string;
  route_code?: string;
  source_kor?: string;
  sort_order?: number;
  group?: string | null;
  route_name: string;
  via?: string | null;
  origin?: string;
  toward?: string;
  jam_operasional?: string | null;
  color: string;
  pref: string;
  source_pref?: string;
  custom?: boolean;
  points_a?: string | null;
  points_b?: string | null;
  termini?: string[];
}

export interface CorridorLine {
  code: string;
  name: string;
  via?: string | null;
  color: string;
  segments: [number, number][][];
}

export interface BusStop {
  sh_id: string;
  sh_name: string;
  lat: number;
  lng: number;
  kor: string;
  corridors: string[];
  corridorColors: string[];
  color: string;
  toward: string;
  bold?: boolean;
  isHalte?: boolean;
}

export interface RawStop {
  sh_id?: string | number;
  sh_name?: string;
  sh_lat?: string | number;
  sh_lng?: string | number;
  kor?: string;
  in_koridor?: string;
  color_koridor?: string;
  color?: string;
  toward?: string;
  added_override?: boolean;
  bold?: boolean;
}

export type RegionId = "jawa-bali" | "sumatera" | "kalimantan" | "sulawesi";

export interface RegionInfo {
  id: RegionId;
  label: string;
  accent: string;
  accentHover: string;
  accentFg: string;
}

export const REGIONS: RegionInfo[] = [
  {
    id: "jawa-bali",
    label: "Jawa-Bali",
    accent: "#715d80",
    accentHover: "#826d93",
    accentFg: "#ffffff",
  },
  {
    id: "sumatera",
    label: "Sumatera & Kep. Riau",
    accent: "#047857",
    accentHover: "#059669",
    accentFg: "#ffffff",
  },
  {
    id: "kalimantan",
    label: "Kalimantan",
    accent: "#0d9488",
    accentHover: "#14b8a6",
    accentFg: "#ffffff",
  },
  {
    id: "sulawesi",
    label: "Sulawesi",
    accent: "#6d28d9",
    accentHover: "#7c3aed",
    accentFg: "#ffffff",
  },
];

export function getRegionById(id: RegionId): RegionInfo {
  return REGIONS.find((r) => r.id === id) ?? REGIONS[0];
}

export interface Operator {
  pref: string;
  city: TargetCityId;
  shortCode: string;
  label: string;
  name: string;
  center: [number, number];
  source: "brt" | "temanbus" | "transjakarta";
  region: RegionId;
  accent: string;
  accentHover: string;
  accentFg: string;
  ringBg: string;
}

export type TargetCityId =
  | "jakarta"
  | "surabaya"
  | "yogyakarta"
  | "bandung"
  | "jatim"
  | "bali"
  | "semarang"
  | "solo"
  | "banyumas"
  | "jateng"
  | "tangerang"
  | "medan"
  | "palembang"
  | "batam"
  | "pekanbaru"
  | "aceh"
  | "banjarbakula"
  | "balikpapan"
  | "palu"
  | "donggala"
  | "makassar"
  | "manado"
  | "bogor";

export interface ExtraStopRoute {
  code: string;
  color: string;
  city?: TargetCityId;
}

export interface StopRouteBadge {
  code: string;
  color: string;
  trackable: boolean;
  city?: TargetCityId;
}

export interface StopArrival {
  busId: string;
  busName: string;
  plate: string | null;
  corridor: string;
  corridorColor: string;
  etaSeconds: number;
  etaMinutes: number;
  isArrivingNow: boolean;
  distanceMeters: number;
  segmentText: string;
  destination: string;
  fixAtMs: number;
  speedKmh: number | null;
}

export const OPERATORS: Operator[] = [
  {
    pref: "3101",
    city: "jakarta",
    shortCode: "B",
    label: "DKI Jakarta",
    name: "Transjakarta",
    center: [-6.2088, 106.8456],
    source: "transjakarta",
    region: "jawa-bali",
    accent: "#00609C",
    accentHover: "#0370B5",
    accentFg: "#ffffff",
    ringBg: "rgba(0, 96, 156, 0.22)",
  },
  {
    pref: "3501",
    city: "surabaya",
    shortCode: "SB",
    label: "Kota Surabaya",
    name: "Suroboyo Bus",
    center: [-7.2575, 112.7521],
    source: "brt",
    region: "jawa-bali",
    accent: "#715d80",
    accentHover: "#826d93",
    accentFg: "#ffffff",
    ringBg: "rgba(113, 93, 128, 0.22)",
  },
  {
    pref: "1",
    city: "yogyakarta",
    shortCode: "YK",
    label: "Yogyakarta",
    name: "Trans Jogja Istimewa",
    center: [-7.785927, 110.391675],
    source: "brt",
    region: "jawa-bali",
    accent: "#eab308",
    accentHover: "#facc15",
    accentFg: "#0f172a",
    ringBg: "rgba(234, 179, 8, 0.22)",
  },
  {
    pref: "63",
    city: "bandung",
    shortCode: "BD",
    label: "Bandung",
    name: "Metro Jabar Trans",
    center: [-6.9175, 107.6191],
    source: "temanbus",
    region: "jawa-bali",
    accent: "#1d4ed8",
    accentHover: "#2563eb",
    accentFg: "#ffffff",
    ringBg: "rgba(29, 78, 216, 0.22)",
  },
  {
    pref: "5",
    city: "jatim",
    shortCode: "JTM",
    label: "Jawa Timur",
    name: "Trans Jatim",
    center: [-7.2575, 112.7521],
    source: "brt",
    region: "jawa-bali",
    accent: "#15803d",
    accentHover: "#16a34a",
    accentFg: "#ffffff",
    ringBg: "rgba(21, 128, 61, 0.22)",
  },
  {
    pref: "15",
    city: "bali",
    shortCode: "DK",
    label: "Bali",
    name: "Trans Metro Dewata, Sarbagita & Intaran",
    center: [-8.657325, 115.220325],
    source: "brt",
    region: "jawa-bali",
    accent: "#c2410c",
    accentHover: "#ea580c",
    accentFg: "#ffffff",
    ringBg: "rgba(194, 65, 12, 0.22)",
  },
  {
    pref: "0",
    city: "semarang",
    shortCode: "SM",
    label: "Semarang",
    name: "Trans Semarang & Trans Jateng Semarang Raya",
    center: [-7.0051, 110.4381],
    source: "brt",
    region: "jawa-bali",
    accent: "#b91c1c",
    accentHover: "#dc2626",
    accentFg: "#ffffff",
    ringBg: "rgba(185, 28, 28, 0.22)",
  },
  {
    pref: "60",
    city: "solo",
    shortCode: "SLO",
    label: "Solo",
    name: "Batik Solo Trans & Trans Jateng Solo Raya",
    center: [-7.562046, 110.812096],
    source: "temanbus",
    region: "jawa-bali",
    accent: "#0f766e",
    accentHover: "#0d9488",
    accentFg: "#ffffff",
    ringBg: "rgba(15, 118, 110, 0.22)",
  },
  {
    pref: "59",
    city: "banyumas",
    shortCode: "BMS",
    label: "Banyumas",
    name: "Trans Banyumas & Trans Jateng",
    center: [-7.428331, 109.236722],
    source: "temanbus",
    region: "jawa-bali",
    accent: "#0284c7",
    accentHover: "#0ea5e9",
    accentFg: "#ffffff",
    ringBg: "rgba(2, 132, 199, 0.22)",
  },
  {
    pref: "3",
    city: "jateng",
    shortCode: "JTG",
    label: "Jawa Tengah",
    name: "Trans Jateng",
    center: [-7.370373, 110.07534],
    source: "brt",
    region: "jawa-bali",
    accent: "#991b1b",
    accentHover: "#b91c1c",
    accentFg: "#ffffff",
    ringBg: "rgba(153, 27, 27, 0.22)",
  },
  {
    pref: "6",
    city: "tangerang",
    shortCode: "TNG",
    label: "Tangerang",
    name: "Trans Tangerang Tayo",
    center: [-6.180141, 106.633685],
    source: "brt",
    region: "jawa-bali",
    accent: "#0369a1",
    accentHover: "#0284c7",
    accentFg: "#ffffff",
    ringBg: "rgba(3, 105, 161, 0.22)",
  },
  {
    pref: "68",
    city: "bogor",
    shortCode: "BOO/F",
    label: "Bogor",
    name: "BisKita Trans Pakuan",
    center: [-6.597147, 106.806039],
    source: "temanbus",
    region: "jawa-bali",
    accent: "#0267c1",
    accentHover: "#037be6",
    accentFg: "#ffffff",
    ringBg: "rgba(2, 103, 193, 0.22)",
  },
  {
    pref: "3502",
    city: "medan",
    shortCode: "MDN",
    label: "Medan",
    name: "Trans Medan WB",
    center: [3.642671, 98.682589],
    source: "brt",
    region: "sumatera",
    accent: "#047857",
    accentHover: "#059669",
    accentFg: "#ffffff",
    ringBg: "rgba(4, 120, 87, 0.22)",
  },
  {
    pref: "13",
    city: "palembang",
    shortCode: "BG",
    label: "Palembang",
    name: "Trans Musi & Feeder LRT",
    center: [-2.964593, 104.742944],
    source: "brt",
    region: "sumatera",
    accent: "#be123c",
    accentHover: "#e11d48",
    accentFg: "#ffffff",
    ringBg: "rgba(190, 18, 60, 0.22)",
  },
  {
    pref: "4",
    city: "batam",
    shortCode: "BP",
    label: "Batam",
    name: "Trans Batam",
    center: [1.088486, 104.031265],
    source: "brt",
    region: "sumatera",
    accent: "#1e40af",
    accentHover: "#1d4ed8",
    accentFg: "#ffffff",
    ringBg: "rgba(30, 64, 175, 0.22)",
  },
  {
    pref: "70",
    city: "pekanbaru",
    shortCode: "BM",
    label: "Pekanbaru",
    name: "Trans Metro Pekanbaru",
    center: [0.500945, 101.448804],
    source: "brt",
    region: "sumatera",
    accent: "#065f46",
    accentHover: "#047857",
    accentFg: "#ffffff",
    ringBg: "rgba(6, 95, 70, 0.22)",
  },
  {
    pref: "9",
    city: "aceh",
    shortCode: "BL",
    label: "Aceh",
    name: "Trans Koetaradja",
    center: [5.528812, 95.326565],
    source: "brt",
    region: "sumatera",
    accent: "#166534",
    accentHover: "#15803d",
    accentFg: "#ffffff",
    ringBg: "rgba(22, 101, 52, 0.22)",
  },
  {
    pref: "61",
    city: "banjarbakula",
    shortCode: "DA",
    label: "Banjarbakula",
    name: "Trans Banjarbakula, Banjarmasin & Banjarbaru",
    center: [-3.426123, 114.71136],
    source: "temanbus",
    region: "kalimantan",
    accent: "#0d9488",
    accentHover: "#14b8a6",
    accentFg: "#ffffff",
    ringBg: "rgba(13, 148, 136, 0.22)",
  },
  {
    pref: "71",
    city: "balikpapan",
    shortCode: "BPN",
    label: "Balikpapan",
    name: "Balikpapan City Trans",
    center: [-1.253674, 116.85239],
    source: "temanbus",
    region: "kalimantan",
    accent: "#4338ca",
    accentHover: "#4f46e5",
    accentFg: "#ffffff",
    ringBg: "rgba(67, 56, 202, 0.22)",
  },
  {
    pref: "12",
    city: "palu",
    shortCode: "DN/A",
    label: "Palu",
    name: "Trans Palu",
    center: [-0.814841, 119.875584],
    source: "brt",
    region: "sulawesi",
    accent: "#6d28d9",
    accentHover: "#7c3aed",
    accentFg: "#ffffff",
    ringBg: "rgba(109, 40, 217, 0.22)",
  },
  {
    pref: "11",
    city: "donggala",
    shortCode: "DN/B",
    label: "Donggala",
    name: "Trans Donggala",
    center: [-0.767792, 119.76567],
    source: "brt",
    region: "sulawesi",
    accent: "#7e22ce",
    accentHover: "#9333ea",
    accentFg: "#ffffff",
    ringBg: "rgba(126, 34, 206, 0.22)",
  },
  {
    pref: "100",
    city: "manado",
    shortCode: "DB",
    label: "Manado",
    name: "Trans Manado",
    center: [1.488675, 124.860216],
    source: "temanbus",
    region: "sulawesi",
    accent: "#b45309",
    accentHover: "#d97706",
    accentFg: "#ffffff",
    ringBg: "rgba(180, 83, 9, 0.22)",
  },
  {
    pref: "23",
    city: "makassar",
    shortCode: "MKS",
    label: "Makassar",
    name: "Trans Sulsel",
    center: [-5.1477, 119.4327],
    source: "brt",
    region: "sulawesi",
    accent: "#0eb6d7",
    accentHover: "#22c5e5",
    accentFg: "#0f172a",
    ringBg: "rgba(14, 182, 215, 0.22)",
  },
];

export function getOperatorByCity(city: TargetCityId): Operator {
  return OPERATORS.find((op) => op.city === city) ?? OPERATORS[0];
}

const ROUTE_NAMES: Record<string, string> = {
  R1: "Purabaya-Tanjung Perak",
  R2: "Kejawan-UNESA",
  R4: "Purabaya-UNAIR C",
  R5: "Benowo-Tunjungan",
  FD2: "PnR Mayjend-Balai Kota",
  FD3: "T.I.J.-Gunung Anyar",
  FD4: "SIER-Kota Lama",
  FD5: "PnR Mayjend-RS BDH",
  FD6: "T.I.J.-Lakarsantri",
  FD7: "Bratang-St. Pasar Turi",
  FD8: "T.O.W.-UNESA",
  FD9: "Menanggal-Manukan",
  FD10: "Keputih-Pasar Atom",
  FD11: "Bratang-Shelter Bulak",
  FD12: "Purabaya-ITS-Kenpark",
};

const YK_ROUTE_NAMES: Record<string, string> = {
  "1A": "Prambanan-Malioboro",
  "1B": "Adisucipto-Ngabean",
  "2A": "Condongcatur-XT Square-Condongcatur",
  "2B": "Condongcatur-XT Square-Condongcatur",
  "3A": "Giwangan-Condongcatur-Giwangan",
  "3B": "Giwangan-Condongcatur-Giwangan",
  "4A": "Giwangan-Condongcatur-Giwangan",
  "4B": "Giwangan-Condongcatur-Giwangan",
  "5A": "Jombor-Janti",
  "5B": "Jombor-Adisucipto",
  "6": "Gamping-Malioboro",
  "8": "Jombor-Malioboro",
  "9": "Giwangan-Jombor",
  "10": "Gamping-Kusumanegara",
  "11": "Giwangan-Cik Di Tiro",
  "12": "Condongcatur-Pakem",
  "13": "Godean-Malioboro",
  "14": "Adisucipto-Pakem",
  "15": "Palbapang-Malioboro",
  L1: "Jombor-Malioboro",
  "L-1": "Jombor-Malioboro",
};

const YK_ROUTE_VIA: Record<string, string> = {
  "2A": "via Malioboro",
  "2B": "via Ngabean",
  "3A": "via Adisucipto-Malioboro",
  "3B": "via Lowanu-UGM",
  "4A": "via Lempuyangan-Kusumanegara",
  "4B": "via Kusumanegara-Lempuyangan",
  "8": "via Demak Ijo",
  L1: "via Jl. Magelang",
  "L-1": "via Jl. Magelang",
};

const IGNORED_STOP_WORDS = new Set(["halte", "terminal", "shelter", "rsud", "rs"]);

const JTM1: ExtraStopRoute = { code: "JTM1", color: "#36780a", city: "jatim" };
const JTM2: ExtraStopRoute = { code: "JTM2", color: "#0389d2", city: "jatim" };
const JTM5: ExtraStopRoute = { code: "JTM5", color: "#340c7e", city: "jatim" };

const EXTRA_BY_ID: Record<string, ExtraStopRoute[]> = {
  "0042372": [JTM2],
  "0042278": [JTM2],
  "0038274": [JTM1, JTM5],
  "0043849": [JTM5],
  "0043855": [JTM5],
  "0043854": [JTM5],
};

const EXTRA_BY_NAME: Record<string, ExtraStopRoute[]> = {
  "halte siwalankerto 2": [JTM2],
  "halte dukuh menanggal": [JTM2],
  "terminal purabaya": [JTM1, JTM5],
  "tanjung torawitan a": [JTM5],
  "tanjung torawitan b": [JTM5],
  "barunawati b": [JTM5],
};

export function compactCode(code: string): string {
  return code.replace(/\s+/g, "");
}

export function sameCorridorCode(a: string, b: string): boolean {
  return a === b || compactCode(a) === compactCode(b);
}

export function corridorKey(c: Corridor): string {
  return (c.source_kor?.trim() || corridorCode(c)).toUpperCase();
}

export function corridorBadgeForKey(
  corridors: Corridor[],
  rawCode: string,
  pref?: string,
): string {
  const corridor = findCorridorByCode(corridors, rawCode);
  const resolvedPref =
    pref ??
    (corridor?.pref != null
      ? String(corridor.pref)
      : corridors[0]?.pref != null
        ? String(corridors[0].pref)
        : "3501");
  return corridorBadgeLabel(corridor ? corridorCode(corridor) : rawCode, resolvedPref);
}

export function findCorridorByCode(corridors: Corridor[], target: string): Corridor | undefined {
  const targetCompact = compactCode(target);
  return (
    corridors.find((c) => {
      const key = corridorKey(c);
      return key === target || compactCode(key) === targetCompact;
    }) ??
    corridors.find((c) => {
      const code = corridorCode(c);
      return code === target || compactCode(code) === targetCompact;
    })
  );
}

export function lookupCorridorValue<T>(
  map: Record<string, T>,
  code: string,
): T | undefined {
  return map[code] ?? map[compactCode(code)];
}

export function corridorCode(c: Corridor): string {
  return (c.kor ?? c.kode ?? c.corridor ?? c.route_code ?? c.id).trim().toUpperCase();
}

export function corridorDisplayName(c: Corridor): string {
  if (c.custom) return c.route_name;
  const pref = String(c.pref ?? "");
  const code = corridorCode(c);
  if (pref === "3501") {
    if (code in ROUTE_NAMES) return ROUTE_NAMES[code];
    if (code === "FD13") return c.route_name.replace(/\bMohamad\b/g, "Moh.");
  } else if (pref === "1") {
    if (code in YK_ROUTE_NAMES) return YK_ROUTE_NAMES[code];
  }
  return c.route_name;
}

export function corridorDisplayVia(c: Corridor): string | null {
  if (typeof c.via === "string") {
    return c.via.trim() || null;
  }
  if (String(c.pref ?? "") !== "1") return null;
  return YK_ROUTE_VIA[corridorCode(c)] ?? null;
}

export function formatStopLabel(text: string): string {
  return text
    .replace(/\bngabean\b/g, "Ngabean")
    .replace(/\bJl\.?\s+Mataram\s+Hotel\s+Akur\b/gi, "Jl. Mataram")
    .replace(/\bMako\s+Lanal\s+Yogyakarta\b/gi, "TPB TNI AL (Utara)")
    .replace(/\bTPB\s+TNI\s+AL\s+1\b/gi, "TPB TNI AL (Selatan)")
    .replace(/\bTERMINAL\s+MAJALAYA\b/g, "Terminal Majalaya");
}

export function corridorBadgeLabel(code: string, pref = "3501"): string {
  const norm = code.trim().toUpperCase();
  if (pref !== "3501") return norm;
  const match = norm.match(/^FD(\d+)$/);
  return match ? match[1] : norm;
}

export function corridorHasTwoDirections(c: Corridor | null | undefined): boolean {
  return Boolean(c?.points_b?.trim());
}

const TRACKING_ALIASES: Record<string, Record<string, string>> = {
  "3501": { SBT: "R1", JTML1: "JTM1" },
  "5": { JTML1: "JTM1", JTML4: "JTM4" },
};

export function trackingCorridorKey(code: string, pref = "3501"): string {
  const norm = code.trim().toUpperCase();
  return TRACKING_ALIASES[pref]?.[norm] ?? norm;
}

export function isMergedCorridorCode(code: string, pref = "3501"): boolean {
  return Boolean(TRACKING_ALIASES[pref]?.[code.trim().toUpperCase()]);
}

const DEFAULT_CITY_GROUPS: Record<string, string[]> = {
  "0": ["Trans Semarang", "Trans Jateng Semarang Raya"],
  "5": ["Gerbangkertosusila", "Malang Raya"],
  "13": ["Trans Musi", "Feeder LRT"],
  "59": ["Trans Banyumas", "Trans Jateng"],
  "60": ["Batik Solo Trans", "Trans Jateng Solo Raya"],
  "61": ["Trans Banjarbakula", "Trans Banjarmasin", "Trans Banjarbaru"],
};

export function defaultCityGroups(pref: string): string[] {
  return [...(DEFAULT_CITY_GROUPS[pref] ?? [])];
}

export function defaultCorridorGroup(
  c: Pick<Corridor, "kor" | "kode" | "corridor" | "route_code" | "id" | "source_kor" | "source_pref">,
  pref: string,
): string {
  const raw = (c.source_kor?.trim() || corridorCode(c as Corridor)).toUpperCase();
  if (pref === "0") {
    if (c.source_pref === "3" || raw === "K1" || raw === "K2" || raw === "K3") {
      return "Trans Jateng Semarang Raya";
    }
    return "Trans Semarang";
  }
  if (pref === "5") {
    if (raw.startsWith("JTM")) return "Gerbangkertosusila";
    if (raw.startsWith("MLG")) return "Malang Raya";
    return "";
  }
  if (pref === "13") {
    if (c.source_pref === "64" || raw.endsWith("P")) return "Trans Musi";
    return "Feeder LRT";
  }
  if (pref === "59") {
    if (c.source_pref === "3" || raw === "B1") {
      return "Trans Jateng";
    }
    return "Trans Banyumas";
  }
  if (pref === "60") {
    if (c.source_pref === "3" || raw === "S1" || raw === "S2") {
      return "Trans Jateng Solo Raya";
    }
    return "Batik Solo Trans";
  }
  if (pref === "61") {
    if (raw.startsWith("BKL-") || c.source_pref === "61") return "Trans Banjarbakula";
    if (raw.startsWith("BJM-") || c.source_pref === "7") return "Trans Banjarmasin";
    if (raw.startsWith("BJB-") || c.source_pref === "10") return "Trans Banjarbaru";
    return "";
  }
  return "";
}

export function resolveCorridorGroup(c: Corridor, pref: string): string {
  if (typeof c.group === "string" && c.group.trim()) {
    return c.group.trim();
  }
  return defaultCorridorGroup(c, pref);
}

export interface CombinedTrackingConfig {
  sourcePref: string;
  stopPrefix: string;
  label: string;
  fallbackCodes: readonly string[];
}

export const COMBINED_TRACKING_BY_PREF: Record<string, CombinedTrackingConfig> = {
  "3501": {
    sourcePref: "5",
    stopPrefix: "jtm:",
    label: "Sembunyikan Trans Jatim",
    fallbackCodes: ["JTM1", "JTML1", "JTM2", "JTM5"],
  },
  "0": {
    sourcePref: "3",
    stopPrefix: "jtg:",
    label: "Sembunyikan Trans Jateng",
    fallbackCodes: ["K1", "K2", "K3"],
  },
  "60": {
    sourcePref: "3",
    stopPrefix: "jtg:",
    label: "Sembunyikan Trans Jateng",
    fallbackCodes: ["S1", "S2"],
  },
  "59": {
    sourcePref: "3",
    stopPrefix: "jtg:",
    label: "Sembunyikan Trans Jateng",
    fallbackCodes: ["B1"],
  },
};

export function combinedTrackingForPref(pref: string): CombinedTrackingConfig | null {
  return COMBINED_TRACKING_BY_PREF[pref] ?? null;
}

export function isCombinedCorridor(
  c: Pick<Corridor, "kor" | "kode" | "corridor" | "route_code" | "id" | "source_kor" | "source_pref">,
  pref: string,
): boolean {
  const cfg = COMBINED_TRACKING_BY_PREF[pref];
  if (!cfg) return false;
  if (c.source_pref === cfg.sourcePref) return true;
  const key = corridorKey(c as Corridor);
  return cfg.fallbackCodes.includes(key);
}

export function mergeGroupNames(base: string[], extra: string[]): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const list of [base, extra]) {
    for (const raw of list) {
      const trimmed = raw.trim();
      if (!trimmed) continue;
      const key = trimmed.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      out.push(trimmed);
    }
  }
  return out;
}

export function resolveCorridorAlias(corridors: Corridor[], rawKey: string): string {
  const norm = rawKey.trim().toUpperCase();
  if (!norm) return "";
  const byKey = corridors.find((c) => sameCorridorCode(corridorKey(c), norm));
  if (byKey) return corridorKey(byKey);
  const byDisplay = corridors.filter((c) => sameCorridorCode(corridorCode(c), norm));
  if (byDisplay.length === 1) return corridorKey(byDisplay[0]);
  return norm;
}

function parseCorridorRank(code: string): [number, number, string] {
  const rMatch = code.match(/^R(\d+)$/);
  if (rMatch) return [0, Number(rMatch[1]), code];
  const fdMatch = code.match(/^FD-?(\d+)$/);
  if (fdMatch) return [1, Number(fdMatch[1]), code];
  const numMatch = code.match(/^(\d+)([A-Z]*)$/);
  if (numMatch) return [2, Number(numMatch[1]), numMatch[2] || ""];
  const dashMatch = code.match(/^([A-Z]+)-?(\d+)([A-Z]*)$/);
  if (dashMatch && dashMatch[1] !== "JTM") {
    return [3, Number(dashMatch[2]), `${dashMatch[1]}${dashMatch[3]}`];
  }
  const jtmMatch = code.match(/^JTM(\d+)$/);
  if (jtmMatch) return [4, Number(jtmMatch[1]), code];
  return [5, 0, code];
}

export function extraStopRoutes(
  stop: Pick<BusStop, "sh_id" | "sh_name">,
  pref = "3501",
): ExtraStopRoute[] {
  if (pref !== "3501") return [];
  return (
    EXTRA_BY_ID[stop.sh_id] ??
    EXTRA_BY_NAME[stop.sh_name.trim().toLowerCase()] ??
    []
  );
}

export function compareCorridorCodes(a: string, b: string): number {
  const [ga, na, sa] = parseCorridorRank(a);
  const [gb, nb, sb] = parseCorridorRank(b);
  if (ga !== gb) return ga - gb;
  if (na !== nb) return na - nb;
  return sa.localeCompare(sb);
}

export function formatIdleAge(fixAgeS: number): string {
  const mins = Math.max(1, Math.round(fixAgeS / 60));
  if (mins < 60) return `${mins} menit lalu`;
  const hrs = Math.floor(mins / 60);
  const rem = mins % 60;
  return rem === 0 ? `${hrs} jam lalu` : `${hrs} jam ${rem} menit lalu`;
}

export function formatOperatingHours(raw?: string | null): string | null {
  const s = raw?.trim();
  if (!s) return null;
  return s.replace(/\s*-\s*/g, "-");
}

export function normalizeColor(raw?: string): string | null {
  const s = raw?.trim().replace(/^#/, "");
  if (!s || !/^(?:[0-9a-f]{3}|[0-9a-f]{6}|[0-9a-f]{8})$/i.test(s)) return null;
  return `#${s}`;
}

export function contrastText(color: string): string {
  const hex = color.replace(/^#/, "");
  const full =
    hex.length === 3
      ? hex
        .split("")
        .map((c) => c + c)
        .join("")
      : hex;
  if (!/^[0-9a-f]{6}$/i.test(full)) return "#ffffff";
  const r = parseInt(full.slice(0, 2), 16) / 255;
  const g = parseInt(full.slice(2, 4), 16) / 255;
  const b = parseInt(full.slice(4, 6), 16) / 255;
  const lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  return lum > 0.58 ? "#0f172a" : "#ffffff";
}

function stopKeywords(text: string): string[] {
  return text
    .toLowerCase()
    .replace(/[^a-z0-9\s]/g, " ")
    .split(/\s+/)
    .filter((w) => w.length >= 3 && !IGNORED_STOP_WORDS.has(w));
}

export function wordOverlap(a: string, b: string): number {
  const wordsA = stopKeywords(a);
  const wordsB = new Set(stopKeywords(b));
  let count = 0;
  for (const w of wordsA) {
    if (wordsB.has(w)) count++;
  }
  return count;
}

export function busMatchesDirection(
  bus: Bus,
  corridor: Corridor | undefined,
  dir: Direction,
): boolean {
  if (!corridor) return true;
  if (!corridorHasTwoDirections(corridor)) return true;
  const origin = (corridor.origin ?? "").trim().toLowerCase();
  const toward = (corridor.toward ?? "").trim().toLowerCase();
  if (origin && toward && origin === toward) return true;
  const busToward = (bus.toward ?? "").trim().toLowerCase();
  if (!origin || !toward || !busToward) return true;

  if (busToward === toward) return dir === "a";
  if (busToward === origin) return dir === "b";
  if (corridor.pref === "5" && corridorCode(corridor) === "JTM4") {
    if (busToward.includes("paciran")) return dir === "a";
    if (busToward.includes("bunder")) return dir === "b";
  }

  const scoreA = wordOverlap(busToward, toward);
  const scoreB = wordOverlap(busToward, origin);
  if (scoreA !== scoreB) {
    return dir === (scoreA > scoreB ? "a" : "b");
  }
  return dir === "a";
}
