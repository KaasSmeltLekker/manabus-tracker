<script setup lang="ts">
import { computed, defineAsyncComponent, onMounted, onBeforeUnmount, ref, watch } from "vue";
import { storeToRefs } from "pinia";
import { apiUrl } from "./config";
import { prefetchMapStyle } from "./mapStyle";
import { CITY_PREF, currentRoute, goCorridor, goHome, goStop } from "./router";
import { getOperatorByCity, getRegionById } from "./stores/transitHelpers";
import {
  contrastText,
  corridorBadgeLabel,
  corridorCode,
  corridorDisplayName,
  findCorridorByCode,
  lookupCorridorValue,
  normalizeColor,
  sameCorridorCode,
  useBusStore,
} from "./stores/buses";
import BrandHeader from "./components/BrandHeader.vue";
import HomeView from "./components/HomeView.vue";
import CorridorList from "./components/CorridorList.vue";

const loadMapView = () => import("./components/MapView.vue");
const loadRoutePanel = () => import("./components/RoutePanel.vue");
const loadStopArrivalPanel = () => import("./components/StopArrivalPanel.vue");
const MapView = defineAsyncComponent(loadMapView);
const RoutePanel = defineAsyncComponent(loadRoutePanel);
const StopArrivalPanel = defineAsyncComponent(loadStopArrivalPanel);
const AdminView = defineAsyncComponent(() => import("./components/AdminView.vue"));

const store = useBusStore();
const {
  corridors,
  stops,
  corridorColors,
  selectedStop,
  focusedTjRoute,
  tjAllRoutes,
  cityPopup,
  siteConfigPref,
  pref,
  connected,
  hasConnectedOnce,
} = storeToRefs(store);

const dismissedPopupSig = ref<Record<string, string>>({});
let popupBackdropMouseDown = false;

const popupSig = computed(() => {
  const p = cityPopup.value;
  if (!p) return "";
  return JSON.stringify([p.title, p.text, p.image_url]);
});

const activeCityPopup = computed(() => {
  const r = currentRoute.value;
  if (r.name === "home" || r.name === "region" || r.name === "admin") return null;
  if (siteConfigPref.value !== pref.value) return null;
  const p = cityPopup.value;
  if (!p || !p.enabled) return null;
  if (!p.title.trim() && !p.text.trim() && !p.image_url.trim()) return null;
  if (dismissedPopupSig.value[pref.value] === popupSig.value) return null;
  return p;
});

type PopupTextSegment = { text: string; href?: string };

const POPUP_LINK_RE =
  /\[([^\]]+)\]\((https:\/\/[^\s)]+)\)|(https:\/\/[^\s<>"']+|www\.[^\s<>"']+)/gi;

function toSafeHttpHref(raw: string): string | null {
  const candidate = /^https:\/\//i.test(raw)
    ? raw
    : /^www\./i.test(raw)
      ? `https://${raw}`
      : null;
  if (!candidate) return null;
  try {
    const parsed = new URL(candidate);
    if (parsed.protocol === "https:") {
      return parsed.href;
    }
  } catch {
    return null;
  }
  return null;
}

function splitTrailingUrlPunctuation(raw: string): { clean: string; trailing: string } {
  let clean = raw;
  let trailing = "";
  while (clean.length > 0) {
    const last = clean[clean.length - 1];
    if (/[.,;:!?'"`>»]/.test(last)) {
      trailing = last + trailing;
      clean = clean.slice(0, -1);
      continue;
    }
    if (last === ")" || last === "]" || last === "}") {
      const open = last === ")" ? "(" : last === "]" ? "[" : "{";
      const opens = clean.split(open).length - 1;
      const closes = clean.split(last).length - 1;
      if (closes > opens) {
        trailing = last + trailing;
        clean = clean.slice(0, -1);
        continue;
      }
    }
    break;
  }
  return { clean, trailing };
}

function parsePopupTextSegments(text: string): PopupTextSegment[] {
  if (!text) return [];
  const out: PopupTextSegment[] = [];
  let lastIndex = 0;
  POPUP_LINK_RE.lastIndex = 0;
  for (const match of text.matchAll(POPUP_LINK_RE)) {
    const idx = match.index ?? 0;
    const mdLabel = match[1];
    const mdUrl = match[2];
    const bareRaw = match[3];

    if (bareRaw && /^www\./i.test(bareRaw) && idx > 0) {
      const prevChar = text[idx - 1];
      if (!/[\s([{"'<>]/.test(prevChar)) {
        continue;
      }
    }

    if (idx > lastIndex) {
      out.push({ text: text.slice(lastIndex, idx) });
    }

    if (mdLabel && mdUrl) {
      const href = toSafeHttpHref(mdUrl);
      if (href) {
        out.push({ text: mdLabel, href });
      } else {
        out.push({ text: match[0] });
      }
      lastIndex = idx + match[0].length;
    } else if (bareRaw) {
      const { clean, trailing } = splitTrailingUrlPunctuation(bareRaw);
      const href = clean ? toSafeHttpHref(clean) : null;
      if (href) {
        out.push({ text: clean, href });
        if (trailing) out.push({ text: trailing });
      } else {
        out.push({ text: match[0] });
      }
      lastIndex = idx + match[0].length;
    }
  }
  if (lastIndex < text.length) {
    out.push({ text: text.slice(lastIndex) });
  }
  return out;
}

const popupTextSegments = computed(() =>
  parsePopupTextSegments(activeCityPopup.value?.text ?? ""),
);

function dismissCityPopup() {
  if (!pref.value) return;
  dismissedPopupSig.value = {
    ...dismissedPopupSig.value,
    [pref.value]: popupSig.value,
  };
}

function onPopupBackdropDown(ev: MouseEvent) {
  popupBackdropMouseDown = ev.target === ev.currentTarget;
}

function onPopupBackdropClick(ev: MouseEvent) {
  const sameBackdrop = popupBackdropMouseDown && ev.target === ev.currentTarget;
  popupBackdropMouseDown = false;
  if (sameBackdrop) {
    dismissCityPopup();
  }
}

function onPopupKeyDown(ev: KeyboardEvent) {
  if (ev.key === "Escape" && activeCityPopup.value) {
    dismissCityPopup();
  }
}

type SheetState = "open" | "peek" | "collapsed";

const focusBus = ref<{ id: string; seq: number } | null>(null);
const focusStop = ref<{ id: string; seq: number } | null>(null);
const activeBusId = ref<string | null>(null);
const sheetEl = ref<HTMLElement | null>(null);
const sheetHeight = ref(0);
let sheetResizeObserver: ResizeObserver | null = null;
const sheetState = ref<SheetState>("open");
const sheetCollapsed = computed(() => sheetState.value === "collapsed");
const sheetDragging = ref(false);
const sheetDragY = ref(0);
let dragStartY = 0;
let dragBaseOffset = 0;
let dragStartTime = 0;
let dragPointerId: number | null = null;
let suppressSheetClick = false;
let restoreStartY: number | null = null;
let suppressRestoreClick = false;

const viewportHeight = ref(
  typeof window !== "undefined" ? window.innerHeight : 800,
);

const mq =
  typeof window !== "undefined" ? window.matchMedia("(min-width: 769px)") : null;
const isDesktop = ref(mq ? mq.matches : true);

function onMediaChange(e: MediaQueryListEvent) {
  isDesktop.value = e.matches;
}

function onResize() {
  viewportHeight.value = window.innerHeight;
}

function getSheetFullHeight(): number {
  return sheetHeight.value || sheetEl.value?.offsetHeight || Math.round(viewportHeight.value * 0.55);
}

function getSheetPeekHeight(fullHeight = getSheetFullHeight()): number {
  if (
    pref.value === "3101" &&
    (currentRoute.value.name === "city" || currentRoute.value.name === "all") &&
    fullHeight <= 140
  ) {
    return fullHeight;
  }
  if (currentRoute.value.name === "corridor" && sheetEl.value) {
    const metaRow = sheetEl.value.querySelector(".meta-row");
    if (metaRow) {
      const measured =
        metaRow.getBoundingClientRect().bottom -
        sheetEl.value.getBoundingClientRect().top;
      if (Number.isFinite(measured) && measured > 80) {
        return Math.min(Math.round(measured), Math.max(120, fullHeight - 50));
      }
    }
    return Math.min(186, Math.max(120, fullHeight - 50));
  }
  return Math.min(112, Math.max(88, fullHeight - 50));
}

function getSheetPeekOffset(fullHeight = getSheetFullHeight()): number {
  return Math.max(0, fullHeight - getSheetPeekHeight(fullHeight));
}

const isFloatingSheet = computed(() => pref.value === "3101");

const isCompactSheet = computed(
  () =>
    pref.value === "3101" &&
    (currentRoute.value.name === "corridor" ||
      currentRoute.value.name === "city" ||
      currentRoute.value.name === "all"),
);

const isJakartaSearchBar = computed(
  () =>
    pref.value === "3101" &&
    (currentRoute.value.name === "city" || currentRoute.value.name === "all"),
);

const mobileBottomInset = computed(() => {
  if (
    isDesktop.value ||
    currentRoute.value.name === "home" ||
    currentRoute.value.name === "region" ||
    currentRoute.value.name === "admin" ||
    (currentRoute.value.name === "city" && pref.value !== "3101") ||
    sheetCollapsed.value
  ) {
    return 0;
  }
  if (sheetState.value === "peek") {
    return isFloatingSheet.value ? sheetHeight.value || 190 : getSheetPeekHeight();
  }
  if (isCompactSheet.value) {
    return (
      sheetHeight.value ||
      (currentRoute.value.name === "corridor"
        ? Math.min(260, Math.round(viewportHeight.value * 0.42))
        : 76)
    );
  }
  return Math.round(viewportHeight.value * 0.55);
});

const activeCorridorColor = computed(() => {
  const r = currentRoute.value;
  if (r.name !== "corridor") return "#0284c7";
  const found = findCorridorByCode(corridors.value, r.code);
  const tjMeta =
    pref.value === "3101"
      ? (focusedTjRoute.value && sameCorridorCode(focusedTjRoute.value.code, r.code)
          ? focusedTjRoute.value
          : tjAllRoutes.value.find((item) => sameCorridorCode(item.code, r.code)))
      : null;
  return (
    normalizeColor(found?.color) ??
    normalizeColor(tjMeta?.color) ??
    lookupCorridorValue(corridorColors.value, r.code) ??
    (pref.value === "3101" ? "#00609C" : "#0284c7")
  );
});

const sheetStyle = computed(() => {
  if (sheetDragging.value) {
    return { transform: `translateY(${sheetDragY.value}px)` };
  }
  if (sheetState.value === "peek") {
    return isFloatingSheet.value
      ? undefined
      : { transform: `translateY(${getSheetPeekOffset()}px)` };
  }
  return undefined;
});

const mobileShellStyle = computed(() => {
  if (sheetCollapsed.value) {
    return { "--sheet-visible-height": "0px" };
  }
  if (sheetDragging.value) {
    const visible = Math.max(0, Math.round(getSheetFullHeight() - sheetDragY.value));
    return { "--sheet-visible-height": `${visible}px` };
  }
  if (sheetState.value === "peek") {
    if (isFloatingSheet.value) {
      return {
        "--sheet-visible-height": sheetHeight.value > 0 ? `${sheetHeight.value + 10}px` : "190px",
      };
    }
    return { "--sheet-visible-height": `${getSheetPeekHeight()}px` };
  }
  if (isCompactSheet.value) {
    const h = sheetHeight.value;
    return {
      "--sheet-visible-height": h > 0
        ? `${h + 10}px`
        : currentRoute.value.name === "corridor"
          ? "260px"
          : "76px",
    };
  }
  return { "--sheet-visible-height": "55dvh" };
});

function onSheetPointerDown(e: PointerEvent) {
  if (sheetCollapsed.value) return;
  const fullHeight = getSheetFullHeight();
  dragBaseOffset =
    sheetState.value === "peek" && !isFloatingSheet.value ? getSheetPeekOffset(fullHeight) : 0;
  dragPointerId = e.pointerId;
  dragStartY = e.clientY;
  dragStartTime = performance.now();
  sheetDragY.value = dragBaseOffset;
  sheetDragging.value = true;
  (e.currentTarget as HTMLElement | null)?.setPointerCapture?.(e.pointerId);
}

function onSheetPointerMove(e: PointerEvent) {
  if (!sheetDragging.value || e.pointerId !== dragPointerId) return;
  const fullHeight = getSheetFullHeight();
  sheetDragY.value = Math.max(0, Math.min(fullHeight, dragBaseOffset + (e.clientY - dragStartY)));
}

function onSheetPointerUp(e: PointerEvent) {
  if (!sheetDragging.value || e.pointerId !== dragPointerId) return;
  const fullHeight = getSheetFullHeight();
  const peekOffset = getSheetPeekOffset(fullHeight);
  const deltaY = e.clientY - dragStartY;
  const endOffset = Math.max(0, Math.min(fullHeight, dragBaseOffset + deltaY));
  const velocity = deltaY / Math.max(1, performance.now() - dragStartTime);
  const wasPeek = sheetState.value === "peek";
  sheetDragging.value = false;
  sheetDragY.value = 0;
  dragPointerId = null;

  if (Math.abs(deltaY) >= 10) {
    suppressSheetClick = true;
    setTimeout(() => {
      suppressSheetClick = false;
    }, 0);
  }

  if (isFloatingSheet.value) {
    if (wasPeek) {
      if (deltaY < -24 || (velocity < -0.35 && deltaY < -14)) {
        sheetState.value = "open";
      } else if (deltaY > 40 || (velocity > 0.35 && deltaY > 20)) {
        sheetState.value = "collapsed";
      } else {
        sheetState.value = "peek";
      }
    } else if (velocity > 0.45 && deltaY > 24) {
      sheetState.value = deltaY <= Math.max(85, fullHeight * 0.45) ? "peek" : "collapsed";
    } else if (deltaY < 32) {
      sheetState.value = "open";
    } else if (deltaY < fullHeight * 0.65) {
      sheetState.value = "peek";
    } else {
      sheetState.value = "collapsed";
    }
    return;
  }

  if (velocity > 0.45 && deltaY > 24) {
    sheetState.value =
      dragBaseOffset === 0 && endOffset <= peekOffset + 55 ? "peek" : "collapsed";
  } else if (velocity < -0.35 && deltaY < -20) {
    sheetState.value = "open";
  } else {
    const dOpen = Math.abs(endOffset - 0);
    const dPeek = Math.abs(endOffset - peekOffset);
    const dCollapsed = Math.abs(endOffset - fullHeight);
    if (dOpen <= dPeek && dOpen <= dCollapsed) {
      sheetState.value = "open";
    } else if (dPeek <= dCollapsed) {
      sheetState.value = "peek";
    } else {
      sheetState.value = "collapsed";
    }
  }
}

function onSheetPointerCancel() {
  sheetDragging.value = false;
  sheetDragY.value = 0;
  dragPointerId = null;
}

function onSheetBarClick() {
  if (suppressSheetClick) return;
  sheetState.value = sheetState.value === "open" ? "peek" : "open";
}

function onRestorePointerDown(e: PointerEvent) {
  restoreStartY = e.clientY;
}

function onRestorePointerUp(e: PointerEvent) {
  if (restoreStartY !== null && restoreStartY - e.clientY > 24) {
    suppressRestoreClick = true;
    setTimeout(() => {
      suppressRestoreClick = false;
    }, 0);
    sheetState.value = "open";
  }
  restoreStartY = null;
}

function onRestoreClick() {
  if (suppressRestoreClick) return;
  sheetState.value = "open";
}

function onFocusBus(id: string) {
  activeBusId.value = id;
  focusBus.value = { id, seq: (focusBus.value?.seq ?? 0) + 1 };
}

function onFocusStop(id: string) {
  focusStop.value = { id, seq: (focusStop.value?.seq ?? 0) + 1 };
}

function onSelectSearchStop(payload: { code: string; stopId: string }) {
  onFocusStop(payload.stopId);
  goCorridor(payload.code);
}

function onOpenStopArrival(stopId: string) {
  goStop(stopId);
}

const mapMode = computed<"all" | "single" | "stop">(() => {
  if (currentRoute.value.name === "corridor") return "single";
  if (currentRoute.value.name === "stop") return "stop";
  return "all";
});

const activeStopId = computed(() =>
  currentRoute.value.name === "stop" ? currentRoute.value.stopId : null,
);

const isFloatingDesktop = computed(() => isDesktop.value && pref.value === "3101");
const isCompactFloatingPanel = computed(
  () =>
    pref.value === "3101" &&
    (currentRoute.value.name === "city" ||
      currentRoute.value.name === "all" ||
      currentRoute.value.name === "corridor"),
);

let prefetchIdleId: number | null = null;
let prefetchTimerId: ReturnType<typeof setTimeout> | null = null;
let mobileMapWarmed = false;
let mobileMapIdleId: number | null = null;
let mobileMapTimerId: ReturnType<typeof setTimeout> | null = null;

function shouldAvoidBackgroundPrefetch(): boolean {
  if (typeof navigator === "undefined") return false;
  const nav = navigator as Navigator & {
    connection?: { saveData?: boolean; effectiveType?: string };
    deviceMemory?: number;
  };
  const conn = nav.connection;
  if (conn?.saveData || conn?.effectiveType === "slow-2g" || conn?.effectiveType === "2g") {
    return true;
  }
  if (typeof nav.hardwareConcurrency === "number" && nav.hardwareConcurrency <= 4) {
    return true;
  }
  if (typeof nav.deviceMemory === "number" && nav.deviceMemory <= 4) {
    return true;
  }
  return false;
}

onMounted(() => {
  mq?.addEventListener("change", onMediaChange);
  window.addEventListener("resize", onResize);
  window.addEventListener("keydown", onPopupKeyDown);
  if (currentRoute.value.name === "home" || currentRoute.value.name === "region") {
    void fetch(apiUrl("/api/health"), { cache: "no-store" }).catch(() => {});
  }
  if (typeof window !== "undefined" && !shouldAvoidBackgroundPrefetch()) {
    const runPrefetch = () => {
      prefetchIdleId = null;
      prefetchTimerId = null;
      void loadRoutePanel();
      if (isDesktop.value) {
        void loadMapView();
        prefetchMapStyle();
      }
    };
    if (typeof window.requestIdleCallback === "function") {
      prefetchIdleId = window.requestIdleCallback(runPrefetch, { timeout: 1500 });
    } else {
      prefetchTimerId = setTimeout(runPrefetch, 600);
    }
  }
});

onBeforeUnmount(() => {
  delete document.documentElement.dataset.city;
  if (
    prefetchIdleId !== null &&
    typeof window !== "undefined" &&
    typeof window.cancelIdleCallback === "function"
  ) {
    window.cancelIdleCallback(prefetchIdleId);
    prefetchIdleId = null;
  }
  if (prefetchTimerId !== null) {
    clearTimeout(prefetchTimerId);
    prefetchTimerId = null;
  }
  if (
    mobileMapIdleId !== null &&
    typeof window !== "undefined" &&
    typeof window.cancelIdleCallback === "function"
  ) {
    window.cancelIdleCallback(mobileMapIdleId);
    mobileMapIdleId = null;
  }
  if (mobileMapTimerId !== null) {
    clearTimeout(mobileMapTimerId);
    mobileMapTimerId = null;
  }
  mq?.removeEventListener("change", onMediaChange);
  window.removeEventListener("resize", onResize);
  window.removeEventListener("keydown", onPopupKeyDown);
  sheetResizeObserver?.disconnect();
  sheetResizeObserver = null;
  store.disconnectLive();
});

watch(
  sheetEl,
  (el) => {
    sheetResizeObserver?.disconnect();
    sheetResizeObserver = null;
    if (!el) {
      sheetHeight.value = 0;
      return;
    }
    sheetHeight.value = Math.round(el.offsetHeight);
    if (typeof ResizeObserver !== "undefined") {
      sheetResizeObserver = new ResizeObserver(() => {
        if (sheetEl.value) {
          sheetHeight.value = Math.round(sheetEl.value.offsetHeight);
        }
      });
      sheetResizeObserver.observe(el);
    }
  },
  { flush: "post" },
);

watch([currentRoute, corridors, isDesktop], ([route, list, desktop]) => {
  if (
    desktop ||
    mobileMapWarmed ||
    route.name !== "city" ||
    list.length === 0 ||
    shouldAvoidBackgroundPrefetch() ||
    typeof window === "undefined"
  ) {
    return;
  }
  mobileMapWarmed = true;
  const warmMobileMap = () => {
    mobileMapIdleId = null;
    mobileMapTimerId = null;
    void loadMapView();
    prefetchMapStyle();
  };
  if (typeof window.requestIdleCallback === "function") {
    mobileMapIdleId = window.requestIdleCallback(warmMobileMap, { timeout: 3000 });
  } else {
    mobileMapTimerId = setTimeout(warmMobileMap, 1500);
  }
});

watch(
  currentRoute,
  (route, prevRoute) => {
    const rootStyle = typeof document !== "undefined" ? document.documentElement.style : null;
    if (route.name === "home" || route.name === "region" || route.name === "admin") {
      delete document.documentElement.dataset.city;
      if (rootStyle) {
        rootStyle.removeProperty("--city-accent");
        rootStyle.removeProperty("--city-accent-hover");
        rootStyle.removeProperty("--city-accent-fg");
        rootStyle.removeProperty("--active-ring-border");
        rootStyle.removeProperty("--active-ring-bg");
      }
      if (route.name === "home" || route.name === "region") {
        dismissedPopupSig.value = {};
      }
    } else {
      const op = getOperatorByCity(route.city);
      document.documentElement.dataset.city = route.city;
      if (rootStyle) {
        rootStyle.setProperty("--city-accent", op.accent);
        rootStyle.setProperty("--city-accent-hover", op.accentHover);
        rootStyle.setProperty("--city-accent-fg", op.accentFg);
        rootStyle.setProperty("--active-ring-border", op.accent);
        rootStyle.setProperty("--active-ring-bg", op.ringBg);
      }
      if (prevRoute?.name === "home" || prevRoute?.name === "region") {
        void store.fetchSiteConfig(CITY_PREF[route.city]);
      }
    }
    if (typeof document !== "undefined") {
      const themeMeta = document.querySelector('meta[name="theme-color"]');
      if (themeMeta) {
        const nextThemeColor =
          route.name === "admin"
            ? "#7f1d1d"
            : route.name === "home"
              ? "#715d80"
              : route.name === "region"
                ? getRegionById(route.region).accent
                : getOperatorByCity(route.city).accent;
        themeMeta.setAttribute("content", nextThemeColor);
      }
    }
    activeBusId.value = null;
    sheetState.value = "open";
    sheetDragging.value = false;
    sheetDragY.value = 0;
  },
  { immediate: true },
);

watch(
  currentRoute,
  (route) => {
    if (route.name === "home" || route.name === "region" || route.name === "admin") {
      store.disconnectLive();
      store.setSelectedStop(null);
      store.setSelectedCorridor(null);
      return;
    }

    if (store.jakartaOnly && route.city !== "jakarta") {
      store.disconnectLive();
      store.setSelectedStop(null);
      store.setSelectedCorridor(null);
      goHome();
      return;
    }

    store.connectLive();
    store.loadCity(CITY_PREF[route.city]);

    if (route.name === "stop") {
      store.setSelectedCorridor(null);
      store.setSelectedStop(route.stopId);
    } else if (route.name === "corridor") {
      store.setSelectedStop(null);
      store.setSelectedCorridor(route.code);
    } else {
      store.setSelectedStop(null);
      store.setSelectedCorridor(null);
    }
  },
  { immediate: true },
);

watch(
  () => store.jakartaOnly,
  (jktOnly) => {
    const route = currentRoute.value;
    if (
      jktOnly &&
      (route.name === "city" ||
        route.name === "all" ||
        route.name === "corridor" ||
        route.name === "stop") &&
      route.city !== "jakarta"
    ) {
      goHome();
    }
  },
);

watch(
  [currentRoute, corridors, stops, selectedStop, focusedTjRoute],
  ([route, list]) => {
    if (route.name === "home" || route.name === "region" || route.name === "admin") {
      document.title =
        route.name === "admin"
          ? "Admin Panel · ManaBus?"
          : route.name === "region"
            ? `${getRegionById(route.region).label} · ManaBus?`
            : "ManaBus? · Pelacak transum berbasis web";
      return;
    }
    if (route.name === "stop") {
      const stop = selectedStop.value;
      document.title = stop ? `${stop.sh_name} · ManaBus?` : "Kedatangan Halte · ManaBus?";
    } else if (route.name === "corridor") {
      const found = findCorridorByCode(list, route.code);
      const tjMeta =
        route.city === "jakarta"
          ? (focusedTjRoute.value && sameCorridorCode(focusedTjRoute.value.code, route.code)
              ? focusedTjRoute.value
              : tjAllRoutes.value.find((item) => sameCorridorCode(item.code, route.code)))
          : null;
      const label = corridorBadgeLabel(
        found ? corridorCode(found) : route.code,
        CITY_PREF[route.city],
      );
      const displayName = found ? corridorDisplayName(found) : tjMeta?.name;
      document.title = displayName ? `${label} ${displayName} · ManaBus?` : `${label} · ManaBus?`;
    } else if (route.name === "city") {
      document.title = `${store.operator.label} · ManaBus?`;
    } else if (route.name === "all") {
      document.title = `Semua Rute ${store.operator.label} · ManaBus?`;
    }
  },
  { immediate: true },
);
</script>

<template>
  <div v-if="currentRoute.name === 'home' || currentRoute.name === 'region'" class="shell home-shell">
    <HomeView />
  </div>

  <div v-else-if="currentRoute.name === 'admin'" class="shell admin-shell">
    <BrandHeader />
    <AdminView />
  </div>

  <div v-else-if="isFloatingDesktop" class="shell floating-desktop">
    <div class="map-pane">
      <MapView
        :mode="mapMode"
        :focus-bus="focusBus"
        :focus-stop="focusStop"
        :active-stop-id="activeStopId"
        @open-stop-arrival="onOpenStopArrival"
      />
    </div>
    <aside class="floating-panel" :class="{ compact: isCompactFloatingPanel }">
      <BrandHeader />
      <div v-if="hasConnectedOnce && !connected" class="conn-banner" role="status">
        Koneksi terputus — menghubungkan ulang…
      </div>
      <div class="floating-body">
        <StopArrivalPanel
          v-if="currentRoute.name === 'stop'"
          :stop-id="currentRoute.stopId"
          :active-bus-id="activeBusId"
          @focus-bus="onFocusBus"
          @recenter-stop="onFocusStop"
        />
        <RoutePanel
          v-else-if="currentRoute.name === 'corridor'"
          :code="currentRoute.code"
          :active-bus-id="activeBusId"
          @focus-bus="onFocusBus"
          @focus-stop="onFocusStop"
        />
        <CorridorList v-else @select-stop="onSelectSearchStop" />
      </div>
    </aside>
  </div>

  <div v-else-if="isDesktop" class="shell desktop">
    <div class="map-pane">
      <MapView
        :mode="mapMode"
        :focus-bus="focusBus"
        :focus-stop="focusStop"
      />
    </div>
    <aside class="sidebar">
      <BrandHeader />
      <div v-if="hasConnectedOnce && !connected" class="conn-banner" role="status">
        Koneksi terputus — menghubungkan ulang…
      </div>
      <div class="sidebar-body">
        <RoutePanel
          v-if="currentRoute.name === 'corridor'"
          :code="currentRoute.code"
          :active-bus-id="activeBusId"
          @focus-bus="onFocusBus"
          @focus-stop="onFocusStop"
        />
        <CorridorList v-else @select-stop="onSelectSearchStop" />
      </div>
    </aside>
  </div>

  <div
    v-else
    class="shell mobile"
    :class="{ 'sheet-hidden': sheetCollapsed, 'sheet-dragging': sheetDragging }"
    :style="mobileShellStyle"
  >
    <BrandHeader />
    <div v-if="hasConnectedOnce && !connected" class="conn-banner" role="status">
      Koneksi terputus — menghubungkan ulang…
    </div>

    <div v-if="currentRoute.name === 'city' && pref !== '3101'" class="mobile-list-pane">
      <CorridorList show-all-routes-button @select-stop="onSelectSearchStop" />
    </div>

    <div v-else class="mobile-stage">
      <div class="map-pane">
        <MapView
          :mode="mapMode"
          :focus-bus="focusBus"
          :focus-stop="focusStop"
          :active-stop-id="activeStopId"
          :bottom-inset="mobileBottomInset"
          @open-stop-arrival="onOpenStopArrival"
        />
      </div>
      <section
        ref="sheetEl"
        class="mobile-sheet"
        :class="{
          peek: sheetState === 'peek',
          collapsed: sheetCollapsed,
          dragging: sheetDragging,
          'compact-sheet': isCompactSheet,
          'floating-sheet': pref === '3101',
          'search-only-sheet': isJakartaSearchBar,
        }"
        :style="sheetStyle"
        :aria-hidden="sheetCollapsed"
      >
        <button
          v-if="!isJakartaSearchBar"
          type="button"
          class="sheet-bar"
          :aria-expanded="!sheetCollapsed"
          :aria-label="sheetState === 'open' ? 'Perkecil panel rute' : 'Tampilkan penuh panel rute'"
          @pointerdown="onSheetPointerDown"
          @pointermove="onSheetPointerMove"
          @pointerup="onSheetPointerUp"
          @pointercancel="onSheetPointerCancel"
          @click="onSheetBarClick"
        >
          <span class="sheet-handle" aria-hidden="true"></span>
        </button>
        <div class="sheet-body">
          <StopArrivalPanel
            v-if="currentRoute.name === 'stop'"
            :stop-id="currentRoute.stopId"
            :active-bus-id="activeBusId"
            @focus-bus="onFocusBus"
            @recenter-stop="onFocusStop"
          />
          <RoutePanel
            v-else-if="currentRoute.name === 'corridor'"
            :code="currentRoute.code"
            :active-bus-id="activeBusId"
            @focus-bus="onFocusBus"
            @focus-stop="onFocusStop"
          />
          <CorridorList v-else @select-stop="onSelectSearchStop" />
        </div>
      </section>
      <button
        v-if="sheetCollapsed"
        type="button"
        class="sheet-restore-btn"
        :aria-label="
          currentRoute.name === 'corridor'
            ? 'Tampilkan info rute'
            : currentRoute.name === 'stop'
              ? 'Tampilkan kedatangan halte'
              : pref === '3101'
                ? 'Tampilkan pencarian'
                : 'Tampilkan daftar rute'
        "
        @pointerdown="onRestorePointerDown"
        @pointerup="onRestorePointerUp"
        @click="onRestoreClick"
      >
        <template v-if="currentRoute.name === 'corridor'">
          <span
            class="restore-badge"
            :style="{
              background: activeCorridorColor,
              color: contrastText(activeCorridorColor),
            }"
          >
            {{ corridorBadgeLabel(currentRoute.code, pref) }}
          </span>
          <span>Tampilkan kembali</span>
        </template>
        <span v-else-if="currentRoute.name === 'stop'">Kedatangan halte</span>
        <span v-else>{{ pref === "3101" ? "Cari rute / halte" : "Daftar rute" }}</span>
        <svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M5 12.5l5-5 5 5" />
        </svg>
      </button>
    </div>
  </div>

  <Teleport to="body">
    <div
      v-if="activeCityPopup"
      class="city-popup-backdrop"
      @mousedown="onPopupBackdropDown"
      @click="onPopupBackdropClick"
    >
      <div
        class="city-popup-card"
        role="dialog"
        aria-modal="true"
        :aria-label="activeCityPopup.title || store.operator.label"
      >
        <div class="city-popup-head">
          <h2 class="city-popup-title">
            {{ activeCityPopup.title || store.operator.label }}
          </h2>
          <button
            type="button"
            class="city-popup-close"
            aria-label="Tutup popup"
            @click="dismissCityPopup()"
          >
            ×
          </button>
        </div>
        <div class="city-popup-body">
          <img
            v-if="activeCityPopup.image_url"
            :src="activeCityPopup.image_url"
            :alt="activeCityPopup.title || store.operator.label"
            class="city-popup-img"
          />
          <p v-if="activeCityPopup.text" class="city-popup-text">
            <template v-for="(seg, idx) in popupTextSegments" :key="idx">
              <a
                v-if="seg.href"
                :href="seg.href"
                target="_blank"
                rel="noopener noreferrer"
                class="city-popup-link"
              >{{ seg.text }}</a>
              <template v-else>{{ seg.text }}</template>
            </template>
          </p>
        </div>
        <div class="city-popup-foot">
          <button
            type="button"
            class="city-popup-ok"
            @click="dismissCityPopup()"
          >
            Tutup
          </button>
        </div>
      </div>
    </div>
  </Teleport>
</template>

<style>
@font-face {
  font-family: "DM Sans";
  src: url("/fonts/DMSans-Variable.ttf") format("truetype");
  font-weight: 100 1000;
  font-style: normal;
  font-display: swap;
}
@font-face {
  font-family: "DM Sans";
  src: url("/fonts/DMSans-Italic-Variable.ttf") format("truetype");
  font-weight: 100 1000;
  font-style: italic;
  font-display: swap;
}
@font-face {
  font-family: "Noto Sans";
  src: url("/fonts/NotoSans-Variable.woff2") format("woff2");
  font-weight: 400 700;
  font-style: normal;
  font-display: swap;
}
@font-face {
  font-family: "Noto Sans";
  src: url("/fonts/NotoSans-Italic-Variable.woff2") format("woff2");
  font-weight: 400 700;
  font-style: italic;
  font-display: swap;
}
@font-face {
  font-family: "Plus Jakarta Sans";
  src: url("/fonts/PlusJakartaSans-Variable.woff2") format("woff2");
  font-weight: 400 700;
  font-style: normal;
  font-display: swap;
}
@font-face {
  font-family: "Plus Jakarta Sans";
  src: url("/fonts/PlusJakartaSans-Italic-Variable.woff2") format("woff2");
  font-weight: 400 700;
  font-style: italic;
  font-display: swap;
}
@font-face {
  font-family: "Fira Sans";
  src: url("/fonts/FiraSans-Regular.ttf") format("truetype");
  font-weight: 400;
  font-style: normal;
  font-display: swap;
}
@font-face {
  font-family: "Fira Sans";
  src: url("/fonts/FiraSans-Italic.ttf") format("truetype");
  font-weight: 400;
  font-style: italic;
  font-display: swap;
}
@font-face {
  font-family: "Fira Sans";
  src: url("/fonts/FiraSans-Medium.ttf") format("truetype");
  font-weight: 500;
  font-style: normal;
  font-display: swap;
}
@font-face {
  font-family: "Fira Sans";
  src: url("/fonts/FiraSans-SemiBold.ttf") format("truetype");
  font-weight: 600;
  font-style: normal;
  font-display: swap;
}
@font-face {
  font-family: "Fira Sans";
  src: url("/fonts/FiraSans-Bold.ttf") format("truetype");
  font-weight: 700;
  font-style: normal;
  font-display: swap;
}
@font-face {
  font-family: "IBM Plex Sans";
  src: url("/fonts/IBMPlexSans-Variable.ttf") format("truetype");
  font-weight: 100 700;
  font-style: normal;
  font-display: swap;
}
@font-face {
  font-family: "Montserrat";
  src: url("/fonts/Montserrat-Regular.ttf") format("truetype");
  font-weight: 400;
  font-style: normal;
  font-display: swap;
}
@font-face {
  font-family: "Montserrat";
  src: url("/fonts/Montserrat-Bold.ttf") format("truetype");
  font-weight: 700;
  font-style: normal;
  font-display: swap;
}
@font-face {
  font-family: "Circular Std";
  src: url("/fonts/CircularStd-Medium.ttf") format("truetype");
  font-weight: 400;
  font-style: normal;
  font-display: swap;
}
@font-face {
  font-family: "Circular Std";
  src: url("/fonts/CircularStd-Medium.ttf") format("truetype");
  font-weight: 500;
  font-style: normal;
  font-display: swap;
}
@font-face {
  font-family: "Circular Std";
  src: url("/fonts/CircularStd-Bold.ttf") format("truetype");
  font-weight: 600;
  font-style: normal;
  font-display: swap;
}
@font-face {
  font-family: "Circular Std";
  src: url("/fonts/CircularStd-Bold.ttf") format("truetype");
  font-weight: 700;
  font-style: normal;
  font-display: swap;
}
:root {
  color-scheme: dark;
  --font-ui: "Noto Sans", system-ui, -apple-system, sans-serif;
  --bg-app: #0f141a;
  --bg-surface: #18202a;
  --bg-surface-hover: #1f2936;
  --bg-surface-active: #243040;
  --bg-accent-card: #18202a;
  --bg-accent-card-hover: #1f2936;
  --bg-elevated: #18202a;
  --bg-elevated-hover: #212c3a;
  --bg-popup: #18202a;
  --bg-attribution: #0f141a;
  --bg-map: #1a1f26;
  --bg-chip: #1e2936;
  --bg-chip-hover: #273547;
  --text-chip: #f1f5f9;
  --text-chip-hover: #ffffff;
  --bg-chip-stale: #131a22;
  --bg-chip-stale-hover: #1b2430;
  --text-chip-stale: #94a3b8;
  --text-chip-stale-hover: #e2e8f0;
  --dot-live: #22c55e;
  --dot-idle: #f59e0b;
  --shadow-chip: none;
  --bg-control-soft: #1b2430;
  --bg-recenter: #18202a;
  --bg-recenter-hover: #222e3d;
  --bg-swap: #222e3d;
  --bg-swap-hover: #2c3b4e;
  --border-swap: #314154;
  --text-swap: #f1f5f9;
  --text-swap-hover: #ffffff;
  --border-subtle: #263241;
  --border-hairline: #263241;
  --border-strong: #314154;
  --border-hover: #42566e;
  --border-popover: #334459;
  --text-primary: #eef2f7;
  --text-strong: #ffffff;
  --text-secondary: #cbd5e1;
  --text-muted: #8b9db3;
  --text-origin: #9cb0c7;
  --text-stale-tip: #fbbf24;
  --text-link: #60a5fa;
  --rail-line: #3b4c61;
  --ep-line: #3b4c61;
  --handle-bg: #3b4c61;
  --handle-bg-hover: #586e8a;
  --scroll-thumb: #2d3b4d;
  --scroll-track: #141b24;
  --scroll-indicator: #475c75;
  --shadow-float: 0 4px 14px rgba(0, 0, 0, 0.48);
  --shadow-popover: 0 12px 28px rgba(0, 0, 0, 0.55);
  --shadow-dropdown: 0 20px 28px -4px rgba(0, 0, 0, 0.65), 0 8px 12px -4px rgba(0, 0, 0, 0.45);
  --shadow-sheet: 0 -8px 28px rgba(0, 0, 0, 0.52);
  --shadow-restore: 0 8px 24px rgba(0, 0, 0, 0.55);
  --err-bg: #2a1418;
  --err-text: #f87171;
  --err-border: #5f242c;
  --active-ring-border: #c4b5d0;
  --active-ring-bg: rgba(167, 139, 250, 0.22);
  --menu-hover: #222e3d;
  --switch-track: #314154;
  --city-accent: #715d80;
  --city-accent-hover: #826d93;
  --city-accent-fg: #ffffff;
}
:root[data-theme="light"] {
  color-scheme: light;
  --bg-app: #f4f6f9;
  --bg-surface: #ffffff;
  --bg-surface-hover: #f1f5f9;
  --bg-surface-active: #f3eef7;
  --bg-accent-card: #ffffff;
  --bg-accent-card-hover: #f1f5f9;
  --bg-elevated: #ffffff;
  --bg-elevated-hover: #ffffff;
  --bg-popup: #ffffff;
  --bg-attribution: #ffffff;
  --bg-map: #e9ecef;
  --bg-chip: #ffffff;
  --bg-chip-hover: #f1f5f9;
  --text-chip: #0f172a;
  --text-chip-hover: #0f172a;
  --bg-chip-stale: #e6ebf1;
  --bg-chip-stale-hover: #dce3ec;
  --text-chip-stale: #64748b;
  --text-chip-stale-hover: #334155;
  --dot-live: #10b981;
  --dot-idle: #f59e0b;
  --shadow-chip: 0 1px 2px rgba(15, 23, 42, 0.05);
  --bg-control-soft: #f1f5f9;
  --bg-recenter: #ffffff;
  --bg-recenter-hover: #f1f5f9;
  --bg-swap: #f1f5f9;
  --bg-swap-hover: #e2e8f0;
  --border-swap: rgba(15, 23, 42, 0.12);
  --text-swap: #1b202b;
  --text-swap-hover: #0f172a;
  --border-subtle: rgba(15, 23, 42, 0.09);
  --border-hairline: #e5e5e5;
  --border-strong: rgba(15, 23, 42, 0.14);
  --border-hover: rgba(15, 23, 42, 0.24);
  --border-popover: #cbd5e1;
  --text-primary: #1e293b;
  --text-strong: #0f172a;
  --text-secondary: #334155;
  --text-muted: #64748b;
  --text-origin: #475569;
  --text-stale-tip: #b45309;
  --text-link: #0284c7;
  --rail-line: #cbd5e1;
  --ep-line: rgba(15, 23, 42, 0.22);
  --handle-bg: rgba(15, 23, 42, 0.22);
  --handle-bg-hover: rgba(15, 23, 42, 0.42);
  --scroll-thumb: rgba(15, 23, 42, 0.18);
  --scroll-track: rgba(15, 23, 42, 0.1);
  --scroll-indicator: rgba(15, 23, 42, 0.36);
  --shadow-float: 0 4px 14px rgba(15, 23, 42, 0.14);
  --shadow-popover: 0 10px 28px rgba(15, 23, 42, 0.16);
  --shadow-dropdown: 0 20px 25px -5px rgba(15, 23, 42, 0.18), 0 8px 10px -6px rgba(15, 23, 42, 0.12);
  --shadow-sheet: 0 -6px 24px rgba(15, 23, 42, 0.14);
  --shadow-restore: 0 6px 20px rgba(15, 23, 42, 0.18);
  --err-bg: #ffffff;
  --err-text: #dc2626;
  --err-border: rgba(220, 38, 38, 0.35);
  --active-ring-border: #715d80;
  --active-ring-bg: rgba(113, 93, 128, 0.22);
  --menu-hover: rgba(15, 23, 42, 0.06);
  --switch-track: rgba(15, 23, 42, 0.18);
}
:root[data-city="surabaya"] {
  --font-ui: "DM Sans", "Noto Sans", system-ui, -apple-system, sans-serif;
}
:root[data-city="jakarta"] {
  --font-ui: "Plus Jakarta Sans", "Noto Sans", system-ui, -apple-system, sans-serif;
}
:root[data-city="yogyakarta"] {
  --font-ui: "Fira Sans", system-ui, -apple-system, sans-serif;
}
:root[data-city="semarang"] {
  --font-ui: "IBM Plex Sans", system-ui, -apple-system, sans-serif;
}
:root[data-city="bandung"] {
  --font-ui: "Circular Std", "Noto Sans", system-ui, -apple-system, sans-serif;
}
html,
body,
#app {
  margin: 0;
  height: 100%;
  overflow: hidden;
  overscroll-behavior: none;
  background: var(--bg-app);
  color: var(--text-primary);
  font-family: var(--font-ui);
  -webkit-tap-highlight-color: transparent;
}
button,
a {
  touch-action: manipulation;
}
button {
  font-family: inherit;
}
.shell {
  width: 100vw;
  height: 100vh;
  height: 100dvh;
  overflow: hidden;
  font-family: var(--font-ui);
}
.shell.home-shell,
.shell.admin-shell {
  display: flex;
  flex-direction: column;
  background: var(--bg-app);
}
.shell.desktop {
  display: flex;
  flex-direction: row;
}
.shell.floating-desktop {
  position: relative;
}
.shell.floating-desktop .map-pane {
  width: 100%;
  height: 100%;
}
.floating-panel {
  position: absolute;
  top: 12px;
  left: 12px;
  z-index: 900;
  width: 344px;
  max-height: min(580px, calc(100dvh - 24px));
  background: var(--bg-app);
  border: 1px solid var(--border-strong);
  border-radius: 18px;
  box-shadow: var(--shadow-popover);
  display: flex;
  flex-direction: column;
}
.floating-panel .brand-bar {
  border-radius: 17px 17px 0 0;
}
.floating-body {
  flex: 1 1 auto;
  min-height: 0;
  overflow: hidden;
  border-radius: 0 0 17px 17px;
  display: flex;
  flex-direction: column;
}
.floating-panel.compact .floating-body {
  flex: 0 1 auto;
}
.shell.mobile {
  display: flex;
  flex-direction: column;
  background: var(--bg-app);
}
.map-pane {
  flex: 1;
  min-width: 0;
  min-height: 0;
  height: 100%;
  position: relative;
}
.mobile-stage {
  position: relative;
  flex: 1;
  min-height: 0;
  overflow: hidden;
}
.shell.mobile .map-pane {
  width: 100%;
  height: 100%;
}
.sidebar {
  width: 360px;
  flex-shrink: 0;
  height: 100%;
  background: var(--bg-app);
  border-left: 1px solid var(--border-subtle);
  display: flex;
  flex-direction: column;
  min-height: 0;
}
.sidebar-body {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.mobile-list-pane {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  padding-bottom: env(safe-area-inset-bottom);
  background: var(--bg-app);
}
.mobile-sheet {
  position: absolute;
  left: 0;
  right: 0;
  bottom: 0;
  z-index: 1000;
  background: var(--bg-app);
  border-radius: 20px 20px 0 0;
  box-shadow: var(--shadow-sheet);
  border-top: 1px solid var(--border-subtle);
  height: 55dvh;
  box-sizing: border-box;
  display: flex;
  flex-direction: column;
  padding-bottom: env(safe-area-inset-bottom);
  transform: translateY(0);
  transition: transform 240ms cubic-bezier(0.22, 1, 0.36, 1);
  will-change: transform;
}
.mobile-sheet.dragging {
  transition: none;
}
.mobile-sheet.compact-sheet {
  height: auto;
  max-height: 56dvh;
}
.mobile-sheet.floating-sheet {
  left: 10px;
  right: 10px;
  bottom: calc(10px + env(safe-area-inset-bottom));
  padding-bottom: 0;
  border-radius: 22px;
  border: 1px solid var(--border-strong);
  overflow: hidden;
}
.mobile-sheet.peek:not(.dragging) .meta-row,
.mobile-sheet.peek:not(.dragging) .stop-panel .panel-top {
  border-bottom-color: transparent;
}
.mobile-sheet.peek:not(.dragging) .bus-bar,
.mobile-sheet.peek:not(.dragging) .stop-list {
  visibility: hidden;
}
.mobile-sheet.floating-sheet.peek {
  height: auto;
}
.mobile-sheet.floating-sheet.peek .bus-bar,
.mobile-sheet.floating-sheet.peek .arrival-scroll {
  display: none;
}
.mobile-sheet.floating-sheet.peek .route-panel.compact-no-stops {
  padding-bottom: 4px;
}
.mobile-sheet.search-only-sheet {
  border-radius: 18px;
}
.mobile-sheet.collapsed {
  transform: translateY(100%);
  pointer-events: none;
}
.mobile-sheet.floating-sheet.collapsed {
  transform: translateY(calc(100% + 24px + env(safe-area-inset-bottom)));
}
.sheet-bar {
  position: relative;
  appearance: none;
  border: none;
  background: transparent;
  height: 36px;
  padding: 0 14px;
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
  touch-action: none;
  user-select: none;
}
.sheet-bar:hover .sheet-handle,
.sheet-bar:active .sheet-handle {
  background: var(--handle-bg-hover);
}
.sheet-handle {
  width: 44px;
  height: 4.5px;
  border-radius: 999px;
  background: var(--handle-bg);
  transition: background-color 140ms ease;
}
.sheet-body {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.sheet-restore-btn {
  position: absolute;
  left: 50%;
  bottom: calc(18px + env(safe-area-inset-bottom));
  transform: translateX(-50%);
  z-index: 1001;
  appearance: none;
  border: 1px solid var(--border-strong);
  background: var(--bg-elevated);
  color: var(--text-primary);
  border-radius: 999px;
  padding: 10px 16px;
  font-size: 0.84rem;
  font-weight: 600;
  display: inline-flex;
  align-items: center;
  gap: 8px;
  box-shadow: var(--shadow-restore);
  cursor: pointer;
  touch-action: none;
  white-space: nowrap;
}
.sheet-restore-btn:active {
  background: var(--bg-elevated-hover);
}
.restore-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  box-sizing: border-box;
  min-width: 24px;
  height: 20px;
  padding: 0 6px;
  border-radius: 6px;
  font-size: 0.72rem;
  font-weight: 700;
  line-height: 1;
}
.leaflet-container {
  background: var(--bg-map);
  font-family: var(--font-ui) !important;
}
.leaflet-control-attribution {
  background: var(--bg-attribution) !important;
  color: var(--text-muted) !important;
  border-top-left-radius: 6px;
  padding: 1px 6px !important;
  font-size: 9.5px !important;
  line-height: 1.3 !important;
}
.leaflet-control-attribution a {
  color: var(--text-link) !important;
}
.leaflet-tooltip {
  background: var(--bg-popup) !important;
  border: 1px solid var(--border-strong) !important;
  border-radius: 12px !important;
  padding: 9px 12px !important;
  color: var(--text-primary) !important;
  box-shadow: var(--shadow-popover) !important;
}
.leaflet-tooltip-top::before {
  border-top-color: var(--bg-popup) !important;
}
.leaflet-tooltip-bottom::before {
  border-bottom-color: var(--bg-popup) !important;
}
.leaflet-tooltip-left::before {
  border-left-color: var(--bg-popup) !important;
}
.leaflet-tooltip-right::before {
  border-right-color: var(--bg-popup) !important;
}
.bus-tip-head {
  display: flex;
  align-items: center;
  gap: 7px;
  font-weight: 700;
  font-size: 13px;
}
.bus-tip-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  box-sizing: border-box;
  min-width: 24px;
  height: 20px;
  padding: 0 6px;
  border-radius: 6px;
  font-size: 11px;
  font-weight: 700;
  line-height: 1;
}
.bus-tip-name {
  color: var(--text-strong);
}
.bus-tip-toward {
  margin-top: 4px;
  font-size: 12px;
  color: var(--text-secondary);
}
.bus-tip-meta {
  margin-top: 2px;
  font-size: 11.5px;
  color: var(--text-muted);
}
.bus-tip-stale {
  margin-top: 3px;
  font-size: 11px;
  color: var(--text-stale-tip);
  font-style: italic;
}
.leaflet-popup-content-wrapper {
  background: var(--bg-popup) !important;
  color: var(--text-primary) !important;
  border: 1px solid var(--border-strong) !important;
  border-radius: 14px !important;
  box-shadow: var(--shadow-popover) !important;
  padding: 0 !important;
}
.leaflet-popup-content {
  margin: 12px 14px !important;
  width: auto !important;
}
.leaflet-popup-tip {
  background: var(--bg-popup) !important;
  border: 1px solid var(--border-strong);
  box-shadow: none !important;
}
.leaflet-container a.leaflet-popup-close-button {
  color: var(--text-muted) !important;
  top: 8px !important;
  right: 8px !important;
  width: 22px !important;
  height: 22px !important;
  font-size: 16px !important;
  line-height: 22px !important;
  border-radius: 6px;
}
.leaflet-container a.leaflet-popup-close-button:hover {
  color: var(--text-strong) !important;
  background: var(--menu-hover);
}
.stop-popup {
  min-width: 182px;
}
.stop-popup-name {
  padding-right: 18px;
  font-size: 1.02rem;
  font-weight: 700;
  line-height: 1.3;
  color: var(--text-strong);
}
.stop-popup-badges {
  margin-top: 7px;
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
}
.stop-popup-badge-btn {
  appearance: none;
  border: none;
  font-family: inherit;
  cursor: pointer;
  transition: opacity 140ms ease, transform 120ms ease;
}
.stop-popup-badge-btn:hover {
  opacity: 0.9;
}
.stop-popup-badge-btn:active {
  transform: scale(0.95);
}
.stop-popup-btn {
  margin-top: 9px;
  width: 100%;
  appearance: none;
  border: none;
  border-radius: 10px;
  background: var(--city-accent);
  color: var(--city-accent-fg);
  font-family: inherit;
  font-size: 0.82rem;
  font-weight: 700;
  padding: 8px 12px;
  cursor: pointer;
  transition: background-color 140ms ease;
}
.stop-popup-btn:hover {
  background: var(--city-accent-hover);
}
.active-stop-icon {
  background: transparent;
  border: none;
  pointer-events: none;
}
.active-stop-ring {
  width: 28px;
  height: 28px;
  box-sizing: border-box;
  border-radius: 50%;
  border: 2.5px solid var(--active-ring-border);
  background: var(--active-ring-bg);
  animation: active-stop-pulse 1.8s ease-out infinite;
}
@keyframes active-stop-pulse {
  0% {
    transform: scale(0.75);
    opacity: 0.95;
  }
  70% {
    transform: scale(1.2);
    opacity: 0.25;
  }
  100% {
    transform: scale(1.25);
    opacity: 0;
  }
}
@media (prefers-reduced-motion: reduce) {
  .active-stop-ring {
    animation: none;
  }
}

@media (max-width: 768px) {
  .shell.mobile .leaflet-bottom.leaflet-right {
    left: 50%;
    right: auto;
    transform: translateX(-50%);
  }
  .leaflet-control-attribution {
    font-size: 8.5px !important;
    padding: 1px 7px !important;
    border-radius: 6px 6px 0 0;
    white-space: nowrap;
  }
  .shell.mobile .leaflet-control-attribution {
    float: none !important;
    margin: 0 0 var(--sheet-visible-height, 55dvh) 0 !important;
    transition: margin-bottom 240ms cubic-bezier(0.22, 1, 0.36, 1);
  }
  .shell.mobile.sheet-dragging .leaflet-control-attribution {
    transition: none;
  }
  .shell.mobile.sheet-hidden .leaflet-control-attribution {
    margin-bottom: 0 !important;
  }
}

.city-popup-backdrop {
  position: fixed;
  inset: 0;
  z-index: 2600;
  background: rgba(15, 20, 26, 0.68);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
  box-sizing: border-box;
}
.city-popup-card {
  width: 100%;
  max-width: 440px;
  max-height: calc(100dvh - 32px);
  background: var(--bg-popup);
  color: var(--text-primary);
  border: 1px solid var(--border-popover);
  border-radius: 12px;
  box-shadow: var(--shadow-dropdown);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.city-popup-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 14px 16px;
  border-bottom: 1px solid var(--border-subtle);
  flex-shrink: 0;
}
.city-popup-title {
  margin: 0;
  font-size: 1rem;
  font-weight: 700;
  color: var(--text-strong);
  min-width: 0;
}
.city-popup-close {
  appearance: none;
  border: 1px solid var(--border-subtle);
  background: var(--bg-app);
  color: var(--text-secondary);
  width: 30px;
  height: 30px;
  border-radius: 8px;
  font-size: 1.15rem;
  line-height: 1;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
}
.city-popup-close:hover {
  color: var(--text-strong);
  border-color: var(--border-hover);
}
.city-popup-body {
  padding: 16px;
  min-height: 0;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.city-popup-img {
  width: auto;
  max-width: 100%;
  max-height: 50vh;
  height: auto;
  margin: 0 auto;
  border-radius: 10px;
  display: block;
  flex-shrink: 0;
}
.city-popup-text {
  margin: 0;
  font-size: 0.92rem;
  line-height: 1.55;
  color: var(--text-primary);
  white-space: pre-line;
  word-break: break-word;
}
.city-popup-link {
  color: var(--text-link);
  text-decoration: underline;
  text-underline-offset: 2px;
  font-weight: 500;
}
.city-popup-link:hover {
  opacity: 0.85;
}
.city-popup-foot {
  padding: 12px 16px;
  border-top: 1px solid var(--border-subtle);
  display: flex;
  justify-content: flex-end;
  flex-shrink: 0;
}
.city-popup-ok {
  appearance: none;
  border: none;
  border-radius: 8px;
  background: var(--city-accent);
  color: var(--city-accent-fg);
  font-family: inherit;
  font-size: 0.85rem;
  font-weight: 700;
  padding: 8px 18px;
  cursor: pointer;
}
.city-popup-ok:hover {
  background: var(--city-accent-hover);
}
.conn-banner {
  background: var(--err-bg);
  color: var(--err-text);
  border-bottom: 1px solid var(--err-border);
  padding: 7px 14px;
  font-size: 0.78rem;
  font-weight: 600;
  text-align: center;
  flex-shrink: 0;
}
</style>
