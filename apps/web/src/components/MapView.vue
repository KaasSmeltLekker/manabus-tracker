<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import L from "leaflet";
import "leaflet/dist/leaflet.css";
import { setWorkerUrl } from "maplibre-gl";
import "maplibre-gl/dist/maplibre-gl.css";
import { maplibreGL } from "@maplibre/maplibre-gl-leaflet";
import { storeToRefs } from "pinia";
import { assetUrl } from "../config";
import { loadMapStyle } from "../mapStyle";
import { CITY_PREF, goCorridor } from "../router";
import { theme, type ThemeMode } from "../theme";
import {
  contrastText,
  corridorBadgeForKey,
  corridorCode,
  corridorKey,
  findCorridorByCode,
  formatIdleAge,
  formatStopLabel,
  isMainBrtCorridor,
  isTjMikrotransRoute,
  lookupCorridorValue,
  normalizeColor,
  resolveCorridorAlias,
  sameCorridorCode,
  stopServingCorridors,
  trackingCorridorKey,
  useBusStore,
  type Bus,
  type BusStop,
  type CorridorLine,
} from "../stores/buses";

if (import.meta.env.PROD) {
  setWorkerUrl(assetUrl("maplibre-gl-worker.mjs"));
}

const props = defineProps<{
  mode: "all" | "single" | "stop";
  focusBus: { id: string; seq: number } | null;
  focusStop: { id: string; seq: number } | null;
  activeStopId?: string | null;
  bottomInset?: number;
}>();

const emit = defineEmits<{
  openStopArrival: [stopId: string];
}>();

const store = useBusStore();
const {
  busesVersion,
  corridors,
  visibleBuses,
  visibleStops,
  visibleCorridorLines,
  selectedCorridor,
  stops,
  selectedStop,
  tjAllStops,
  showMainBrt,
  showNbrtLintas,
  showMikrotrans,
  showTransJabodetabek,
  showTransBandara,
  showRoyaltrans,
  showRouteLines,
  operator,
  corridorColors,
  hiddenCombinedCorridorKeys,
  hideCombinedForCurrentCity,
  focusedTjRoute,
  userLocation,
  locationPanSeq,
  trackingLocation,
  refreshingLocation,
  locationError,
} = storeToRefs(store);

const isJakarta = computed(() => store.pref === "3101");

const FALLBACK_COLOR = "#0284c7";

const isTouchDevice =
  typeof window !== "undefined" && window.matchMedia("(pointer: coarse)").matches;
const isLowEndDevice =
  typeof navigator !== "undefined" &&
  ((typeof navigator.hardwareConcurrency === "number" && navigator.hardwareConcurrency <= 4) ||
    (typeof (navigator as Navigator & { deviceMemory?: number }).deviceMemory === "number" &&
      (navigator as Navigator & { deviceMemory?: number }).deviceMemory! <= 4) ||
    (typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches));

interface BusMarkerEntry {
  marker: L.Marker;
  lat: number;
  lng: number;
  color: string;
  deg: number;
  stale: boolean;
  compact: boolean;
  tipKey: string;
}

const mapEl = ref<HTMLElement | null>(null);
const canZoomIn = ref(true);
const canZoomOut = ref(true);

function syncZoomState() {
  if (!map) return;
  const z = map.getZoom();
  canZoomIn.value = z < map.getMaxZoom();
  canZoomOut.value = z > map.getMinZoom();
}

function zoomIn() {
  if (!map) return;
  const next = Math.min(map.getMaxZoom(), map.getZoom() + 1);
  map.flyTo(map.getCenter(), next, { duration: 0.25, easeLinearity: 0.5 });
}

function zoomOut() {
  if (!map) return;
  const next = Math.max(map.getMinZoom(), map.getZoom() - 1);
  map.flyTo(map.getCenter(), next, { duration: 0.25, easeLinearity: 0.5 });
}

type StopMarker = L.CircleMarker | L.Marker;

let map: L.Map | undefined;
let glLayer: ReturnType<typeof maplibreGL> | undefined;
let routeRenderer: L.Canvas | undefined;
let routeCasingLayer: L.LayerGroup | undefined;
let routeLayer: L.LayerGroup | undefined;
let activeStopLayer: L.LayerGroup | undefined;
let stopRenderer: L.Canvas | undefined;
let stopLayer: L.LayerGroup | undefined;
let userLayer: L.LayerGroup | undefined;
let fittedCode: string | null = null;
let fittedStopId: string | null = null;
let pendingFocusStopId: string | null = null;
let disposed = false;
let hoverCloseTimer: ReturnType<typeof setTimeout> | null = null;
let hoveredPopupMarker: StopMarker | null = null;
let pinnedPopupMarker: StopMarker | null = null;
let resizeObserver: ResizeObserver | undefined;
let lastBusTap: { id: string; at: number } | null = null;
const markers = new Map<string, BusMarkerEntry>();
const stopMarkers = new Map<string, StopMarker>();

function cancelPopupClose() {
  if (hoverCloseTimer) {
    clearTimeout(hoverCloseTimer);
    hoverCloseTimer = null;
  }
}

function schedulePopupClose(target: StopMarker) {
  cancelPopupClose();
  if (pinnedPopupMarker === target) return;
  hoverCloseTimer = setTimeout(() => {
    hoverCloseTimer = null;
    if (hoveredPopupMarker === target && pinnedPopupMarker !== target) {
      target.closePopup();
    }
  }, 260);
}

function esc(s: string): string {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function isDarkColor(color: string): boolean {
  const hex = color.replace(/^#/, "");
  const full =
    hex.length === 3
      ? hex
          .split("")
          .map((c) => c + c)
          .join("")
      : hex;
  if (!/^[0-9a-f]{6}$/i.test(full)) return false;
  const r = parseInt(full.slice(0, 2), 16) / 255;
  const g = parseInt(full.slice(2, 4), 16) / 255;
  const b = parseInt(full.slice(4, 6), 16) / 255;
  return 0.2126 * r + 0.7152 * g + 0.0722 * b < 0.22;
}

function busDisplayCorridor(b: Bus): string {
  if (!b.corridor) return "";
  const raw = b.corridor.trim().toUpperCase();
  const tracked = trackingCorridorKey(raw, store.pref);
  return resolveCorridorAlias(corridors.value, tracked);
}

function busColor(b: Bus, colorMap: Record<string, string>): string {
  const direct = normalizeColor(b.color ?? undefined);
  if (direct) return direct;
  if (!b.corridor) return FALLBACK_COLOR;
  const key = busDisplayCorridor(b);
  return (
    lookupCorridorValue(colorMap, key) ??
    lookupCorridorValue(colorMap, b.corridor.trim().toUpperCase()) ??
    FALLBACK_COLOR
  );
}

function arrowIcon(color: string, heading: number, stale: boolean, compact = false): L.DivIcon {
  const deg = Number.isFinite(heading) ? Math.round(heading) : 0;
  const safeColor = normalizeColor(color) ?? FALLBACK_COLOR;
  const box = compact ? 24 : 34;
  const half = box / 2;
  const svgSize = compact ? 18 : 28;
  const strokeWidth = compact ? 2 : 1.8;
  return L.divIcon({
    className: "bus-arrow-icon",
    iconSize: [box, box],
    iconAnchor: [half, half],
    html: `<div class="bus-arrow${stale ? " stale" : ""}" style="width:${box}px;height:${box}px;transform: rotate(${deg}deg)"><svg viewBox="0 0 24 24" width="${svgSize}" height="${svgSize}" aria-hidden="true"><path d="M12 2L20 21L12 16.5L4 21Z" fill="${safeColor}" stroke="#ffffff" stroke-width="${strokeWidth}" stroke-linejoin="round"/></svg></div>`,
  });
}

function tooltip(b: Bus, color: string): string {
  const safeColor = normalizeColor(color) ?? FALLBACK_COLOR;
  const code = busDisplayCorridor(b);
  const badge = code ? corridorBadgeForKey(corridors.value, code, store.pref) : "?";
  const titleName = b.name ?? b.vehicle_type ?? "";
  const head = `<div class="bus-tip-head"><span class="bus-tip-badge" style="background:${safeColor};color:${contrastText(safeColor)}">${esc(badge)}</span><span class="bus-tip-name">${esc(titleName)}</span></div>`;
  const sub = b.toward || b.route_name || "";
  const toward = sub
    ? `<div class="bus-tip-toward">${esc(formatStopLabel(sub))}</div>`
    : "";
  const nextLine = b.next_halte
    ? `<div class="bus-tip-meta">Berikutnya: ${esc(formatStopLabel(b.next_halte))}</div>`
    : "";
  const statusText =
    b.vehicle_type && b.name
      ? esc(b.vehicle_type)
      : b.plate
        ? esc(b.plate)
        : "";
  const meta = statusText ? `<div class="bus-tip-meta">${statusText}</div>` : "";
  const stale = b.stale
    ? `<div class="bus-tip-stale">Diperbarui ${formatIdleAge(b.fix_age_s)}</div>`
    : "";
  return `${head}${toward}${nextLine}${meta}${stale}`;
}

function routeTooltip(line: CorridorLine): string {
  const safeColor = normalizeColor(line.color) ?? FALLBACK_COLOR;
  const head = `<div class="bus-tip-head"><span class="bus-tip-badge" style="background:${safeColor};color:${contrastText(safeColor)}">${esc(corridorBadgeForKey(corridors.value, line.code, store.pref))}</span><span class="bus-tip-name">${esc(line.name)}</span></div>`;
  const via = line.via ? `<div class="bus-tip-toward">${esc(line.via)}</div>` : "";
  return `${head}${via}`;
}

function isTjBrtStop(stop: BusStop): boolean {
  if (stop.isHalte === true) return true;
  if (isMainBrtCorridor(stop.kor)) return true;
  return stop.corridors.some((c) => isMainBrtCorridor(c));
}

function formatStopPopupName(stop: BusStop): string {
  const name = stop.sh_name.trim();
  if (isJakarta.value && isTjBrtStop(stop) && !/\s-\s*brt$/i.test(name)) {
    return `${name} - BRT`;
  }
  return stop.sh_name;
}

function buildStopPopup(stop: BusStop, colorMap: Record<string, string>): HTMLElement {
  const wrap = document.createElement("div");
  wrap.className = "stop-popup";

  const title = document.createElement("div");
  title.className = "stop-popup-name";
  title.textContent = formatStopPopupName(stop);
  wrap.appendChild(title);

  const allStopsSource = isJakarta.value ? tjAllStops.value : stops.value;
  const allBadges = stopServingCorridors(
    stop,
    allStopsSource,
    colorMap,
    store.pref,
    corridors.value,
    hiddenCombinedCorridorKeys.value,
  );
  const activeKey =
    !isJakarta.value && props.mode === "single"
      ? selectedCorridor.value?.trim().toUpperCase() ?? ""
      : "";
  const activeCorridor = activeKey ? findCorridorByCode(corridors.value, activeKey) : undefined;
  const activeTargets = [
    activeKey,
    activeCorridor ? corridorKey(activeCorridor) : "",
    activeCorridor ? corridorCode(activeCorridor) : "",
  ].filter(Boolean);
  const badges =
    activeTargets.length > 0
      ? allBadges.filter((badge) => {
          if (badge.city) return true;
          const resolved = resolveCorridorAlias(corridors.value, badge.code);
          const probes = [badge.code, resolved].filter(Boolean);
          return !probes.some((p) => activeTargets.some((t) => sameCorridorCode(p, t)));
        })
      : allBadges;
  if (badges.length > 0) {
    const row = document.createElement("div");
    row.className = "stop-popup-badges";
    for (const badge of badges) {
      const chip = document.createElement("button");
      chip.type = "button";
      chip.className = "bus-tip-badge stop-popup-badge-btn";
      chip.style.background = badge.color;
      chip.style.color = contrastText(badge.color);
      chip.textContent = corridorBadgeForKey(
        corridors.value,
        badge.code,
        badge.city ? CITY_PREF[badge.city] : store.pref,
      );
      chip.addEventListener("click", (e) => {
        e.stopPropagation();
        map?.closePopup();
        goCorridor(badge.code, badge.city);
      });
      row.appendChild(chip);
    }
    wrap.appendChild(row);
  }

  if (isJakarta.value) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "stop-popup-btn";
    btn.textContent = "Lihat kedatangan";
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      map?.closePopup();
      emit("openStopArrival", stop.sh_id);
    });
    wrap.appendChild(btn);
  }

  return wrap;
}

function effectiveBottomInset(): number {
  if (!map) return 0;
  const raw = props.bottomInset ?? 0;
  if (raw <= 0) return 0;
  return Math.min(raw, Math.max(0, map.getSize().y - 120));
}

function setViewWithInset(latlng: L.LatLngExpression, zoom: number) {
  if (!map) return;
  const bottomInset = effectiveBottomInset();
  const leftInset = isJakarta.value && typeof window !== "undefined" && window.innerWidth >= 769 ? 356 : 0;
  if (bottomInset > 0 || leftInset > 0) {
    const pt = map.project(latlng, zoom);
    const shifted = map.unproject(
      L.point(pt.x - leftInset / 2, pt.y + bottomInset / 2),
      zoom,
    );
    map.setView(shifted, zoom);
  } else {
    map.setView(latlng, zoom);
  }
}

function fitActiveStop() {
  if (!map || props.mode !== "stop" || !props.activeStopId) return;
  if (fittedStopId === props.activeStopId) return;
  const marker = stopMarkers.get(props.activeStopId);
  if (marker) {
    setViewWithInset(marker.getLatLng(), Math.max(map.getZoom(), 15));
    fittedStopId = props.activeStopId;
    return;
  }
  const sel = selectedStop.value;
  if (sel && sel.sh_id.toLowerCase() === props.activeStopId.toLowerCase()) {
    setViewWithInset([sel.lat, sel.lng], Math.max(map.getZoom(), 15));
    fittedStopId = props.activeStopId;
  }
}

function syncActiveStopHighlight() {
  if (!map || !activeStopLayer) return;
  activeStopLayer.clearLayers();
  if (props.mode !== "stop" || !props.activeStopId) return;
  const target =
    stopMarkers.get(props.activeStopId)?.getLatLng() ??
    (selectedStop.value?.sh_id.toLowerCase() === props.activeStopId.toLowerCase()
      ? L.latLng(selectedStop.value.lat, selectedStop.value.lng)
      : null);
  if (!target) return;
  L.marker(target, {
    pane: "activeStopPane",
    icon: L.divIcon({
      className: "active-stop-icon",
      iconSize: [28, 28],
      iconAnchor: [14, 14],
      html: '<div class="active-stop-ring"></div>',
    }),
    interactive: false,
  }).addTo(activeStopLayer);
}

function fitSelectedRoute() {
  if (!map) return;
  if (props.mode !== "single") {
    if (fittedCode !== null) {
      fittedCode = null;
      if (props.mode !== "stop") {
        setViewWithInset(operator.value.center, isJakarta.value ? 13 : 12);
      }
    }
    return;
  }
  const code = selectedCorridor.value;
  if (!code || fittedCode === code) return;
  const lines = visibleCorridorLines.value;
  if (lines.length === 0) return;
  const bounds = L.latLngBounds([]);
  for (const line of lines) {
    for (const seg of line.segments) {
      for (const pt of seg) {
        bounds.extend(pt);
      }
    }
  }
  if (bounds.isValid()) {
    const inset = effectiveBottomInset();
    const leftPad = isJakarta.value && typeof window !== "undefined" && window.innerWidth >= 769 ? 372 : 40;
    map.fitBounds(bounds, {
      paddingTopLeft: [leftPad, 40],
      paddingBottomRight: [40, 40 + inset],
      maxZoom: 15,
    });
    fittedCode = code;
  }
}

function isLightColor(color: string): boolean {
  const hex = color.replace(/^#/, "");
  const full =
    hex.length === 3
      ? hex
          .split("")
          .map((c) => c + c)
          .join("")
      : hex;
  if (!/^[0-9a-f]{6}$/i.test(full)) return false;
  const r = parseInt(full.slice(0, 2), 16) / 255;
  const g = parseInt(full.slice(2, 4), 16) / 255;
  const b = parseInt(full.slice(4, 6), 16) / 255;
  return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.72;
}

function syncRoutes() {
  if (!map || !routeCasingLayer || !routeLayer || !routeRenderer) return;
  routeCasingLayer.clearLayers();
  routeLayer.clearLayers();
  if (isJakarta.value && !showRouteLines.value) return;
  const focused = selectedCorridor.value !== null;
  const lines = visibleCorridorLines.value;
  const denseNetwork = isJakarta.value && !focused && lines.length > 20;
  const casingWeight = denseNetwork ? 3.8 : focused ? 8 : 5.5;
  const lineWeight = denseNetwork ? 2.4 : focused ? 5 : 3.5;
  const lineOpacity = denseNetwork ? 0.72 : focused ? 0.95 : 0.82;

  if (!denseNetwork) {
    for (const line of lines) {
      const casingColor =
        theme.value === "light"
          ? isLightColor(line.color)
            ? "#475569"
            : "#ffffff"
          : isDarkColor(line.color)
            ? "#d6d0c4"
            : "#181511";
      const casingOpacity =
        theme.value === "light"
          ? focused
            ? 0.95
            : 0.88
          : isDarkColor(line.color)
            ? focused
              ? 0.85
              : 0.65
            : focused
              ? 0.92
              : 0.78;
      for (const segment of line.segments) {
        L.polyline(segment, {
          pane: "routesPane",
          renderer: routeRenderer,
          color: casingColor,
          weight: casingWeight,
          opacity: casingOpacity,
          lineCap: "round",
          lineJoin: "round",
          interactive: false,
        }).addTo(routeCasingLayer);
      }
    }
  }

  const allowRouteInteraction = props.mode === "all" && !focused;
  for (const line of lines) {
    const tip = allowRouteInteraction ? routeTooltip(line) : "";
    for (const segment of line.segments) {
      const polyline = L.polyline(segment, {
        pane: "routesPane",
        renderer: routeRenderer,
        color: line.color,
        weight: lineWeight,
        opacity: lineOpacity,
        lineCap: "round",
        lineJoin: "round",
        interactive: allowRouteInteraction,
      });
      if (allowRouteInteraction) {
        polyline.bindTooltip(tip, { sticky: true, opacity: 1 }).on("click", () => {
          goCorridor(line.code);
        });
      }
      polyline.addTo(routeLayer);
    }
  }
}

function stopStyleFor(
  filtered: boolean,
  touch: boolean,
  color: string,
  isHalte?: boolean,
) {
  if (filtered) {
    return {
      radius: touch ? 6.5 : 5.5,
      color,
      weight: 2.2,
      opacity: 0.95,
    };
  }
  if (isHalte === false) {
    return {
      radius: touch ? 5.8 : 4.8,
      color,
      weight: 1.8,
      opacity: 0.9,
    };
  }
  return {
    radius: touch ? 5.5 : 4.5,
    color,
    weight: 1.8,
    opacity: 0.92,
  };
}

function brtStopSquareIcon(filtered: boolean, touch: boolean, color: string): L.DivIcon {
  const safeColor = normalizeColor(color) ?? "#111111";
  const boxSize = filtered ? (touch ? 22 : 20) : touch ? 20 : 18;
  const hitSize = touch ? 30 : 24;
  const borderWidth = filtered ? 3 : 2.6;
  const radius = filtered ? 5.5 : 4.5;
  return L.divIcon({
    className: "tj-brt-stop-icon",
    iconSize: [hitSize, hitSize],
    iconAnchor: [hitSize / 2, hitSize / 2],
    popupAnchor: [0, -Math.ceil(boxSize / 2)],
    html: `<div class="tj-brt-stop-sq" style="width:${boxSize}px;height:${boxSize}px;border-color:${safeColor};border-width:${borderWidth}px;border-radius:${radius}px"></div>`,
  });
}

function createStopMarker(
  stop: BusStop,
  style: { radius: number; color: string; weight: number; opacity: number },
  touch: boolean,
  filtered: boolean,
  isBrtSquare: boolean,
): StopMarker {
  const marker: StopMarker = isBrtSquare
    ? L.marker([stop.lat, stop.lng], {
        pane: "brtStopsPane",
        icon: brtStopSquareIcon(filtered, touch, style.color),
      })
    : L.circleMarker([stop.lat, stop.lng], {
        pane: "stopsPane",
        renderer: stopRenderer,
        radius: style.radius,
        color: style.color,
        weight: style.weight,
        opacity: style.opacity,
        fillColor: "#ffffff",
        fillOpacity: 0.95,
      });

  marker.bindPopup(() => buildStopPopup(stop, corridorColors.value), {
    className: "stop-popup-shell",
    minWidth: 210,
    maxWidth: 270,
    offset: [0, -2],
    autoPan: false,
  });

  marker.off("click");
  if (touch) {
    marker.on("click", () => {
      if (marker.isPopupOpen()) {
        marker.closePopup();
      } else {
        marker.openPopup();
      }
    });
  } else {
    marker.on("mouseover", () => {
      cancelPopupClose();
      hoveredPopupMarker = marker;
      if (!marker.isPopupOpen()) {
        pinnedPopupMarker = null;
        marker.openPopup();
      }
    });
    marker.on("mouseout", () => {
      schedulePopupClose(marker);
    });
    marker.on("click", () => {
      cancelPopupClose();
      if (pinnedPopupMarker === marker && marker.isPopupOpen()) {
        pinnedPopupMarker = null;
        marker.closePopup();
      } else {
        pinnedPopupMarker = marker;
        hoveredPopupMarker = marker;
        if (!marker.isPopupOpen()) {
          marker.openPopup();
        }
      }
    });
    marker.on("popupopen", () => {
      const el = marker.getPopup()?.getElement();
      if (!el) return;
      el.onmouseenter = () => cancelPopupClose();
      el.onmouseleave = () => schedulePopupClose(marker);
    });
    marker.on("popupclose", () => {
      if (pinnedPopupMarker === marker) pinnedPopupMarker = null;
      if (hoveredPopupMarker === marker) hoveredPopupMarker = null;
    });
  }
  return marker;
}

let lastStopRenderMode = "";
let stopRafId: number | null = null;

function scheduleSyncStops() {
  if (stopRafId !== null) return;
  stopRafId = requestAnimationFrame(() => {
    stopRafId = null;
    syncStops();
  });
}

function syncStops() {
  if (!map || !stopLayer || !stopRenderer || disposed) return;
  const touch =
    typeof window !== "undefined" && window.matchMedia("(pointer: coarse)").matches;

  if (isJakarta.value) {
    const focusedStopMode = props.mode === "single" || selectedCorridor.value !== null;
    const modeKey = `${selectedCorridor.value ?? "overview"}|${showMainBrt.value ? 1 : 0}|${showNbrtLintas.value ? 1 : 0}|${showMikrotrans.value ? 1 : 0}|${showTransJabodetabek.value ? 1 : 0}|${showTransBandara.value ? 1 : 0}|${showRoyaltrans.value ? 1 : 0}`;
    const styleChanged = lastStopRenderMode !== modeKey;
    lastStopRenderMode = modeKey;

    let targetStops = visibleStops.value;
    if (!focusedStopMode) {
      const bounds = map.getBounds().pad(0.2);
      const inView = targetStops.filter((st) => bounds.contains([st.lat, st.lng]));
      const cap = isLowEndDevice ? 220 : isTouchDevice ? 300 : 450;
      if (inView.length > cap) {
        const hubs = inView.filter((st) => st.isHalte === true);
        if (hubs.length >= cap) {
          const sampled: typeof hubs = [];
          const step = hubs.length / cap;
          for (let i = 0; i < cap; i++) {
            sampled.push(hubs[Math.floor(i * step)]);
          }
          targetStops = sampled;
        } else {
          const nonHubs = inView.filter((st) => st.isHalte !== true);
          const rem = cap - hubs.length;
          const sampled: typeof nonHubs = [];
          if (nonHubs.length <= rem) {
            sampled.push(...nonHubs);
          } else {
            const step = nonHubs.length / rem;
            for (let i = 0; i < rem; i++) {
              sampled.push(nonHubs[Math.floor(i * step)]);
            }
          }
          targetStops = [...hubs, ...sampled];
        }
      } else {
        targetStops = inView;
      }
      if (
        props.activeStopId &&
        selectedStop.value &&
        selectedStop.value.sh_id.toLowerCase() === props.activeStopId.toLowerCase() &&
        !targetStops.some((st) => st.sh_id.toLowerCase() === props.activeStopId?.toLowerCase())
      ) {
        targetStops = [...targetStops, selectedStop.value];
      }
    }

    const renderSet = new Set(targetStops.map((st) => st.sh_id));
    for (const [id, marker] of stopMarkers) {
      if (renderSet.has(id) && !styleChanged) continue;
      if (!renderSet.has(id) && marker.isPopupOpen()) continue;
      if (!renderSet.has(id)) {
        stopLayer.removeLayer(marker);
        stopMarkers.delete(id);
        if (hoveredPopupMarker === marker) hoveredPopupMarker = null;
        if (pinnedPopupMarker === marker) pinnedPopupMarker = null;
      }
    }

    const activeTjColor = focusedStopMode
      ? (visibleCorridorLines.value[0]?.color ?? "#00609C")
      : "#111111";

    for (const stop of targetStops) {
      const brtSquare = isTjBrtStop(stop);
      const stroke = focusedStopMode ? activeTjColor : "#111111";
      const style = stopStyleFor(focusedStopMode, touch, stroke, stop.isHalte);
      const existing = stopMarkers.get(stop.sh_id);
      if (existing) {
        if (styleChanged) {
          if (existing instanceof L.CircleMarker) {
            existing.setStyle(style);
          } else {
            existing.setIcon(brtStopSquareIcon(focusedStopMode, touch, stroke));
          }
        }
        continue;
      }
      const marker = createStopMarker(stop, style, touch, focusedStopMode, brtSquare);
      marker.addTo(stopLayer);
      stopMarkers.set(stop.sh_id, marker);
    }
    return;
  }

  lastStopRenderMode = "";
  cancelPopupClose();
  hoveredPopupMarker = null;
  pinnedPopupMarker = null;
  stopLayer.clearLayers();
  stopMarkers.clear();
  const filtered = selectedCorridor.value !== null;
  const sel = selectedCorridor.value;
  const activeColor = sel ? (lookupCorridorValue(corridorColors.value, sel) ?? null) : null;

  for (const stop of visibleStops.value) {
    if (stopMarkers.has(stop.sh_id)) continue;
    const stroke = props.mode === "all" ? "#111111" : (activeColor ?? stop.color);
    const style = stopStyleFor(filtered, touch, stroke);
    const marker = createStopMarker(stop, style, touch, filtered, false);
    marker.addTo(stopLayer);
    stopMarkers.set(stop.sh_id, marker);
  }

  if (pendingFocusStopId) {
    const target = stopMarkers.get(pendingFocusStopId);
    if (target) {
      setViewWithInset(target.getLatLng(), Math.max(map.getZoom(), 15));
      cancelPopupClose();
      pinnedPopupMarker = target;
      hoveredPopupMarker = target;
      target.openPopup();
      pendingFocusStopId = null;
    }
  }
}

let markerRafId: number | null = null;
let markerThrottleTimer: ReturnType<typeof setTimeout> | null = null;
let lastMarkerSyncMs = 0;

function onMapVisibilityChange() {
  if (typeof document !== "undefined" && document.visibilityState === "visible") {
    scheduleSyncMarkers();
  }
}

function scheduleSyncMarkers() {
  if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
  if (markerRafId !== null || markerThrottleTimer !== null) return;
  const minIntervalMs = isLowEndDevice ? 350 : isTouchDevice ? 200 : isJakarta.value ? 150 : 0;
  const elapsed = performance.now() - lastMarkerSyncMs;
  const run = () => {
    markerRafId = requestAnimationFrame(() => {
      markerRafId = null;
      lastMarkerSyncMs = performance.now();
      syncMarkers();
    });
  };
  if (minIntervalMs > 0 && elapsed < minIntervalMs) {
    markerThrottleTimer = setTimeout(() => {
      markerThrottleTimer = null;
      run();
    }, minIntervalMs - elapsed);
  } else {
    run();
  }
}

function busTipKey(b: Bus, color: string): string {
  const age = b.stale ? formatIdleAge(b.fix_age_s) : "";
  return `${color}|${busDisplayCorridor(b)}|${b.name ?? ""}|${b.toward ?? ""}|${b.route_name ?? ""}|${b.next_halte ?? ""}|${b.plate ?? ""}|${age}`;
}

function syncMarkers() {
  if (!map || disposed) return;
  if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
  const allCurrent = visibleBuses.value;
  const colorMap = corridorColors.value;
  let currentEntries = Object.entries(allCurrent);

  if (isJakarta.value && !selectedCorridor.value) {
    const bounds = map.getBounds().pad(0.25);
    const activeId = props.focusBus?.id;
    currentEntries = currentEntries.filter(
      ([id, b]) => id === activeId || bounds.contains([b.lat, b.lng]),
    );
  }

  const renderSet = new Set(currentEntries.map(([id]) => id));
  for (const [id, entry] of markers) {
    if (!renderSet.has(id)) {
      entry.marker.remove();
      markers.delete(id);
    }
  }
  for (const [id, bus] of currentEntries) {
    const color = busColor(bus, colorMap);
    const compact = isJakarta.value && isTjMikrotransRoute(bus.corridor, bus.vehicle_type);
    const deg =
      bus.heading != null && Number.isFinite(bus.heading)
        ? (((Math.round(bus.heading / 5) * 5) % 360) + 360) % 360
        : 0;

    const entry = markers.get(id);
    if (!entry) {
      const marker = L.marker([bus.lat, bus.lng], {
        icon: arrowIcon(color, deg, bus.stale, compact),
      }).addTo(map);
      marker.bindTooltip(
        () => {
          const latest = visibleBuses.value[id];
          if (!latest) return "";
          return tooltip(latest, busColor(latest, corridorColors.value));
        },
        { opacity: 1 },
      );
      const openBusRoute = () => {
        if (!isJakarta.value || props.mode !== "all") return;
        const latest = visibleBuses.value[id];
        if (latest?.corridor) {
          goCorridor(latest.corridor);
        }
      };
      marker.on("dblclick", (e) => {
        L.DomEvent.stop(e);
        lastBusTap = null;
        openBusRoute();
      });
      marker.on("click", (e) => {
        if (!isTouchDevice) return;
        const now = performance.now();
        if (lastBusTap && lastBusTap.id === id && now - lastBusTap.at <= 350) {
          lastBusTap = null;
          L.DomEvent.stop(e);
          openBusRoute();
        } else {
          lastBusTap = { id, at: now };
        }
      });
      markers.set(id, {
        marker,
        lat: bus.lat,
        lng: bus.lng,
        color,
        deg,
        stale: bus.stale,
        compact,
        tipKey: "",
      });
    } else {
      if (entry.lat !== bus.lat || entry.lng !== bus.lng) {
        entry.marker.setLatLng([bus.lat, bus.lng]);
        entry.lat = bus.lat;
        entry.lng = bus.lng;
      }
      if (entry.color !== color || entry.compact !== compact) {
        entry.marker.setIcon(arrowIcon(color, deg, bus.stale, compact));
        entry.color = color;
        entry.deg = deg;
        entry.stale = bus.stale;
        entry.compact = compact;
      } else if (entry.deg !== deg || entry.stale !== bus.stale) {
        const arrow = entry.marker.getElement()?.querySelector<HTMLElement>(".bus-arrow");
        if (arrow) {
          arrow.style.transform = `rotate(${deg}deg)`;
          arrow.classList.toggle("stale", bus.stale);
        } else {
          entry.marker.setIcon(arrowIcon(color, deg, bus.stale, compact));
        }
        entry.deg = deg;
        entry.stale = bus.stale;
      }
      if (entry.marker.isTooltipOpen()) {
        const tipKey = busTipKey(bus, color);
        if (entry.tipKey !== tipKey) {
          entry.marker.setTooltipContent(tooltip(bus, color));
          entry.tipKey = tipKey;
        }
      }
    }
  }
}

function syncUserLocation() {
  if (!map || !userLayer) return;
  userLayer.clearLayers();
  const loc = userLocation.value;
  if (!loc) return;
  L.circle([loc.lat, loc.lng], {
    radius: Math.min(loc.accuracy, 500),
    color: "#0284c7",
    weight: 1,
    opacity: 0.35,
    fillColor: "#38bdf8",
    fillOpacity: 0.14,
    interactive: false,
  }).addTo(userLayer);
  L.marker([loc.lat, loc.lng], {
    icon: L.divIcon({
      className: "user-loc-icon",
      iconSize: [20, 20],
      iconAnchor: [10, 10],
      html: '<div class="user-loc-dot"></div>',
    }),
    zIndexOffset: 1000,
  })
    .bindTooltip("Lokasi GPSmu", { opacity: 1 })
    .addTo(userLayer);
}

let appliedMapTheme: ThemeMode | null = null;

async function applyMapStyle(mode: ThemeMode) {
  try {
    const style = await loadMapStyle(mode);
    if (disposed || theme.value !== mode) return;
    glLayer?.getMaplibreMap()?.setStyle(style);
    appliedMapTheme = mode;
  } catch {
  }
}

onMounted(() => {
  disposed = false;
  if (!mapEl.value) return;
  const initialZoom = isJakarta.value ? 13 : 12;
  map = L.map(mapEl.value, {
    maxZoom: 19,
    zoomControl: false,
    bounceAtZoomLimits: false,
  }).setView(operator.value.center, initialZoom);
  map.attributionControl?.setPrefix(false);
  map.on("zoomend", syncZoomState);
  map.on("moveend", () => {
    if (isJakarta.value) {
      scheduleSyncMarkers();
      scheduleSyncStops();
    }
  });
  if (effectiveBottomInset() > 0) {
    setViewWithInset(operator.value.center, initialZoom);
  }

  const routesPane = map.createPane("routesPane");
  routesPane.style.zIndex = "410";
  const stopsPane = map.createPane("stopsPane");
  stopsPane.style.zIndex = "420";
  const activeStopPane = map.createPane("activeStopPane");
  activeStopPane.style.zIndex = "425";
  const brtStopsPane = map.createPane("brtStopsPane");
  brtStopsPane.style.zIndex = "430";

  const isTouch =
    typeof window !== "undefined" && window.matchMedia("(pointer: coarse)").matches;
  routeRenderer = L.canvas({ pane: "routesPane", padding: 0.5 }).addTo(map);
  routeCasingLayer = L.layerGroup().addTo(map);
  routeLayer = L.layerGroup().addTo(map);
  activeStopLayer = L.layerGroup().addTo(map);
  stopRenderer = L.canvas({
    pane: "stopsPane",
    padding: 0.5,
    tolerance: isTouch ? 12 : 4,
  }).addTo(map);
  stopLayer = L.layerGroup().addTo(map);
  userLayer = L.layerGroup().addTo(map);

  syncRoutes();
  syncStops();
  syncActiveStopHighlight();
  syncMarkers();
  syncUserLocation();
  fitSelectedRoute();
  fitActiveStop();
  syncZoomState();

  resizeObserver = new ResizeObserver(() => {
    if (!map) return;
    map.invalidateSize({ animate: false });
    requestAnimationFrame(() => {
      if (!disposed) glLayer?.getMaplibreMap()?.resize();
    });
  });
  resizeObserver.observe(mapEl.value);

  const initialTheme = theme.value;
  if (typeof document !== "undefined") {
    document.addEventListener("visibilitychange", onMapVisibilityChange);
  }
  void loadMapStyle(initialTheme)
    .then((style) => {
      if (!map || disposed) return;
      glLayer = maplibreGL({
        style,
        pixelRatio:
          typeof window !== "undefined"
            ? Math.min(window.devicePixelRatio || 1, isLowEndDevice ? 1.25 : isTouchDevice ? 1.5 : 2)
            : 1,
        canvasContextAttributes: {
          antialias: !(isLowEndDevice || isTouchDevice),
        },
        fadeDuration: isLowEndDevice ? 0 : 150,
        attributionControl: {
          customAttribution:
            '&copy; <a href="https://openfreemap.org" target="_blank" rel="noopener">OpenFreeMap</a> &middot; <a href="https://www.openmaptiles.org/" target="_blank" rel="noopener">OpenMapTiles</a> &middot; <a href="https://www.openstreetmap.org/copyright" target="_blank" rel="noopener">OSM</a>',
        },
      }).addTo(map);
      appliedMapTheme = initialTheme;
      if (theme.value !== initialTheme) {
        void applyMapStyle(theme.value);
      }
    })
    .catch(() => {});
});

onBeforeUnmount(() => {
  disposed = true;
  if (typeof document !== "undefined") {
    document.removeEventListener("visibilitychange", onMapVisibilityChange);
  }
  if (markerThrottleTimer !== null) {
    clearTimeout(markerThrottleTimer);
    markerThrottleTimer = null;
  }
  if (markerRafId !== null) {
    cancelAnimationFrame(markerRafId);
    markerRafId = null;
  }
  if (stopRafId !== null) {
    cancelAnimationFrame(stopRafId);
    stopRafId = null;
  }
  pendingFocusStopId = null;
  lastBusTap = null;
  cancelPopupClose();
  hoveredPopupMarker = null;
  pinnedPopupMarker = null;
  appliedMapTheme = null;
  resizeObserver?.disconnect();
  resizeObserver = undefined;
  markers.clear();
  stopMarkers.clear();
  userLayer?.clearLayers();
  stopLayer?.clearLayers();
  activeStopLayer?.clearLayers();
  routeLayer?.clearLayers();
  routeCasingLayer?.clearLayers();
  userLayer = undefined;
  stopLayer = undefined;
  activeStopLayer = undefined;
  stopRenderer = undefined;
  routeLayer = undefined;
  routeCasingLayer = undefined;
  routeRenderer = undefined;
  glLayer = undefined;
  map?.remove();
  map = undefined;
});

watch(theme, (next) => {
  syncRoutes();
  if (glLayer && appliedMapTheme !== next) {
    void applyMapStyle(next);
  }
});

watch(operator, (op) => {
  fittedCode = null;
  fittedStopId = null;
  pendingFocusStopId = null;
  if (map) setViewWithInset(op.center, op.pref === "3101" ? 13 : 12);
});

watch([visibleCorridorLines, selectedCorridor, () => props.mode], () => {
  syncRoutes();
  fitSelectedRoute();
});
watch(focusedTjRoute, () => {
  syncRoutes();
  syncStops();
  scheduleSyncMarkers();
  fitSelectedRoute();
});
watch([() => props.mode, () => props.activeStopId, selectedStop], () => {
  if (props.mode !== "stop") fittedStopId = null;
  syncStops();
  syncActiveStopHighlight();
  fitActiveStop();
});
watch(
  [visibleStops, selectedCorridor, corridorColors, corridors, hideCombinedForCurrentCity, () => props.mode],
  syncStops,
);
watch(
  [busesVersion, selectedCorridor, corridorColors, corridors, hideCombinedForCurrentCity],
  scheduleSyncMarkers,
);
watch(hideCombinedForCurrentCity, () => {
  map?.closePopup();
});
watch([showMainBrt, showNbrtLintas, showMikrotrans, showTransJabodetabek, showTransBandara, showRoyaltrans], () => {
  syncRoutes();
  syncStops();
  scheduleSyncMarkers();
});
watch(showRouteLines, syncRoutes);
watch(userLocation, syncUserLocation, { deep: true });
watch(locationPanSeq, (seq) => {
  if (seq > 0 && map && userLocation.value) {
    setViewWithInset(
      [userLocation.value.lat, userLocation.value.lng],
      Math.max(map.getZoom(), 15),
    );
  }
});
watch(
  () => props.focusBus,
  (focus) => {
    if (!map || !focus) return;
    let entry = markers.get(focus.id);
    if (!entry) {
      const bus = visibleBuses.value[focus.id] ?? store.buses[focus.id];
      if (!bus) return;
      setViewWithInset([bus.lat, bus.lng], Math.max(map.getZoom(), 16));
      syncMarkers();
      entry = markers.get(focus.id);
      entry?.marker.openTooltip();
      return;
    }
    setViewWithInset(entry.marker.getLatLng(), Math.max(map.getZoom(), 16));
    entry.marker.openTooltip();
  },
);
watch(
  () => props.focusStop,
  (focus) => {
    if (!map || !focus) return;
    let marker = stopMarkers.get(focus.id);
    if (!marker) {
      const key = focus.id.toLowerCase();
      const target =
        visibleStops.value.find((st) => st.sh_id.toLowerCase() === key) ??
        tjAllStops.value.find((st) => st.sh_id.toLowerCase() === key) ??
        stops.value.find((st) => st.sh_id.toLowerCase() === key);
      if (target) {
        setViewWithInset([target.lat, target.lng], Math.max(map.getZoom(), 15));
        syncStops();
        marker = stopMarkers.get(focus.id) ?? stopMarkers.get(target.sh_id);
      }
      if (!marker) {
        pendingFocusStopId = focus.id;
        return;
      }
    }
    pendingFocusStopId = null;
    setViewWithInset(marker.getLatLng(), Math.max(map.getZoom(), 15));
    cancelPopupClose();
    pinnedPopupMarker = marker;
    hoveredPopupMarker = marker;
    marker.openPopup();
  },
);
</script>

<template>
  <div class="map-wrap">
    <div ref="mapEl" class="map"></div>

    <div class="map-top-right">
      <div class="map-controls-stack">
        <div class="map-zoom-group" role="group" aria-label="Kontrol zoom peta">
          <button
            type="button"
            class="map-zoom-btn"
            :disabled="!canZoomIn"
            aria-label="Perbesar peta"
            title="Perbesar"
            @click="zoomIn"
          >
            <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" aria-hidden="true">
              <path d="M12 5v14M5 12h14" />
            </svg>
          </button>
          <span class="map-zoom-sep" aria-hidden="true"></span>
          <button
            type="button"
            class="map-zoom-btn"
            :disabled="!canZoomOut"
            aria-label="Perkecil peta"
            title="Perkecil"
            @click="zoomOut"
          >
            <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" aria-hidden="true">
              <path d="M5 12h14" />
            </svg>
          </button>
        </div>

        <button
          type="button"
          class="map-loc-btn"
          :class="{
            active: trackingLocation,
            locating: refreshingLocation || (trackingLocation && !userLocation),
          }"
          :aria-label="trackingLocation ? 'Perbarui lokasi saya' : 'Tampilkan lokasi saya'"
          :title="trackingLocation ? 'Perbarui lokasi saya' : 'Tampilkan lokasi saya'"
          @click="store.locateUser()"
        >
          <svg viewBox="0 0 24 24" width="21" height="21" fill="currentColor" aria-hidden="true">
            <path d="M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8zm8.94 3A8.994 8.994 0 0 0 13 3.06V1h-2v2.06A8.994 8.994 0 0 0 3.06 11H1v2h2.06A8.994 8.994 0 0 0 11 20.94V23h2v-2.06A8.994 8.994 0 0 0 20.94 13H23v-2h-2.06zM12 19a7 7 0 1 1 0-14 7 7 0 0 1 0 14z" />
          </svg>
        </button>
      </div>

      <div v-if="locationError" class="map-loc-err">{{ locationError }}</div>
    </div>
  </div>
</template>

<style scoped>
.map-wrap {
  position: relative;
  width: 100%;
  height: 100%;
}
.map {
  width: 100%;
  height: 100%;
}
.map-top-right {
  position: absolute;
  top: 12px;
  right: 12px;
  z-index: 800;
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 8px;
  pointer-events: none;
}
.map-controls-stack {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
}
.map-zoom-group {
  box-sizing: border-box;
  display: inline-flex;
  flex-direction: column;
  align-items: center;
  gap: 2px;
  width: 40px;
  padding: 4px;
  border-radius: 999px;
  border: 1.5px solid var(--border-strong);
  background: var(--bg-surface);
  box-shadow: var(--shadow-float);
  pointer-events: auto;
}
.map-zoom-btn {
  box-sizing: border-box;
  appearance: none;
  border: none;
  padding: 0;
  margin: 0;
  width: 30px;
  height: 30px;
  border-radius: 50%;
  background: transparent;
  color: var(--text-primary);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  touch-action: manipulation;
  -webkit-tap-highlight-color: initial;
  transition: background-color 140ms ease, color 140ms ease;
}
.map-zoom-sep {
  width: 18px;
  height: 1px;
  margin: 1px auto;
  background: var(--border-strong);
  flex-shrink: 0;
}
.map-zoom-btn:hover:not(:disabled) {
  background: var(--bg-surface-hover);
  color: var(--text-strong);
}
.map-zoom-btn:disabled {
  opacity: 0.38;
  cursor: default;
}
.map-loc-btn {
  box-sizing: border-box;
  pointer-events: auto;
  appearance: none;
  width: 48px;
  height: 48px;
  border-radius: 50%;
  border: 1.5px solid var(--border-strong);
  background: var(--bg-surface);
  color: var(--text-primary);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  touch-action: manipulation;
  box-shadow: var(--shadow-float);
  transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease, transform 120ms ease;
}
.map-loc-btn:hover {
  background: var(--bg-surface-hover);
  color: var(--text-strong);
}
.map-loc-btn:active {
  transform: scale(0.96);
}
.map-loc-btn.active {
  background: var(--city-accent);
  border-color: transparent;
  color: var(--city-accent-fg);
}
.map-loc-btn.active:hover {
  background: var(--city-accent-hover);
  color: var(--city-accent-fg);
}
.map-loc-btn.locating svg {
  animation: loc-pulse 1.2s ease-in-out infinite;
}
@keyframes loc-pulse {
  0%,
  100% {
    opacity: 1;
  }
  50% {
    opacity: 0.4;
  }
}
.map-loc-err {
  pointer-events: auto;
  max-width: 240px;
  text-align: right;
  background: var(--err-bg);
  border: 1px solid var(--err-border);
  color: var(--err-text);
  font-size: 0.74rem;
  padding: 6px 10px;
  border-radius: 10px;
}

@media (max-width: 768px) {
  .map-top-right {
    top: 10px;
    right: 10px;
  }
  .map-zoom-group {
    width: 44px;
  }
  .map-zoom-btn {
    width: 34px;
    height: 34px;
  }
  .map-loc-btn {
    width: 50px;
    height: 50px;
  }
}
</style>

<style>
.tj-brt-stop-icon {
  background: transparent;
  border: none;
  display: flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
}
.tj-brt-stop-sq {
  box-sizing: border-box;
  background: #ffffff;
  border-style: solid;
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.4);
}
.bus-arrow-icon {
  background: transparent;
  border: none;
  pointer-events: none;
}
.bus-arrow {
  display: flex;
  align-items: center;
  justify-content: center;
  pointer-events: none;
}
.bus-arrow svg {
  pointer-events: none;
  transition: transform 120ms ease;
}
.bus-arrow svg path {
  pointer-events: auto;
  cursor: pointer;
}
@media (hover: hover) {
  .bus-arrow-icon:hover .bus-arrow svg {
    transform: scale(1.18);
  }
}
.bus-arrow.stale {
  opacity: 0.45;
}
.user-loc-icon {
  background: transparent;
  border: none;
}
.user-loc-dot {
  width: 14px;
  height: 14px;
  margin: 3px;
  border-radius: 50%;
  background: #0284c7;
  border: 2.5px solid #ffffff;
  box-shadow: 0 0 0 4px rgba(56, 189, 248, 0.3), 0 1px 5px rgba(0, 0, 0, 0.6);
}
</style>
