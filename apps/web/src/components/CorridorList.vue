<script setup lang="ts">
import { computed, ref } from "vue";
import { storeToRefs } from "pinia";
import { type CityId, goAll, goCorridor, goStop } from "../router";
import {
  compareCorridorCodes,
  contrastText,
  corridorBadgeForKey,
  corridorBadgeLabel,
  corridorCode,
  corridorDisplayName,
  corridorDisplayVia,
  corridorKey,
  defaultCityGroups,
  extraStopRoutes,
  findCorridorByCode,
  isMainBrtCorridor,
  isMergedCorridorCode,
  lookupCorridorValue,
  mergeGroupNames,
  normalizeColor,
  resolveCorridorAlias,
  resolveCorridorGroup,
  sameCorridorCode,
  tjRouteCategoryLabel,
  tjRouteToCorridor,
  useBusStore,
  type BusStop,
  type Corridor,
} from "../stores/buses";

defineProps<{
  showAllRoutesButton?: boolean;
}>();

const emit = defineEmits<{
  selectStop: [payload: { code: string; stopId: string }];
}>();

const store = useBusStore();
const {
  pref,
  loadingCorridors,
  loadError,
  corridors,
  visibleCorridors,
  tjAllRoutes,
  corridorGroups: customCityGroups,
  stops,
  busCountsByCorridor,
  stopCountsByCorridor,
  corridorColors,
  combinedTrackingConfig,
  hideCombinedForCurrentCity,
  hiddenCombinedCorridorKeys,
} = storeToRefs(store);

const query = ref("");

const TRANSIT_MAPS: Record<string, { href: string; meta: string }> = {
  "1": { href: "https://s.id/TransitMapYK", meta: "s.id/TransitMapYK" },
  "0": { href: "https://s.id/TransitMapSM", meta: "s.id/TransitMapSM" },
  "60": {
    href: "https://ugc.production.linktr.ee/7ba7e0ca-cd46-43ef-a397-9663ac127138_20261102-Peta-Solo.pdf",
    meta: "Peta Solo",
  },
  "15": {
    href: "https://upload.wikimedia.org/wikipedia/commons/0/09/Bus_Map_of_Denpasar_Raya.pdf",
    meta: "Bus Map of Denpasar Raya",
  },
  "63": {
    href: "https://transportforbandung.org/assets/peta/Peta_FDTB_November_2026.pdf",
    meta: "Peta Transportasi Bandung Raya",
  },
  "3101": {
    href: "https://transportforjakarta.or.id/wp-content/uploads/2026/09/2026-08c-Peta-Integrasi-Jakarta-FDTJ-Web-3.pdf",
    meta: "Peta Integrasi Transportasi Umum Jakarta",
  },
  "6": {
    href: "https://drive.google.com/file/d/1SPf25vPtoTfwHtwaspUsmWS-VqJRZWW6/view",
    meta: "Peta Transportasi Kota Tangerang",
  },
  "68": {
    href: "https://transportforjakarta.or.id/wp-content/uploads/2026/08/2608a-Peta-Transportasi-Umum-Massal-Kota-Bogor-web.pdf",
    meta: "Peta Transportasi Kota Bogor",
  },
  "59": {
    href: "https://s.id/TransitMapBMS",
    meta: "Peta Transportasi Banyumas",
  },
  "3502": {
    href: "https://transportforjakarta.or.id/wp-content/uploads/2026/03/Peta-BRT-Medan-2026.pdf",
    meta: "Peta Transportasi Medan Raya",
  },
  "13": {
    href: "https://drive.google.com/file/d/1-iflQabQELSZOGQR1Lp1e6Dlf7QFJohe/view",
    meta: "Peta Transportasi Kota Palembang",
  },
  "23": {
    href: "https://upload.wikimedia.org/wikipedia/commons/6/65/Transit_Network_Map_of_Makassar.pdf",
    meta: "Peta Jaringan Transportasi Makassar",
  },
  "71": {
    href: "https://s.id/TransitMapBPN",
    meta: "s.id/TransitMapBPN",
  },
};

const transitMap = computed(() => TRANSIT_MAPS[pref.value] ?? null);

const normalizedQuery = computed(() => query.value.trim().toLowerCase());
const isSearchOnly = computed(() => pref.value === "3101");

function normalizeSearchText(raw: string): string {
  return raw
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, " ")
    .trim();
}

function matchesSearchQuery(search: string, fields: (string | undefined)[]): boolean {
  const normQ = normalizeSearchText(search);
  if (!normQ) return true;
  const tokens = normQ.split(" ");
  const haystack = normalizeSearchText(fields.filter(Boolean).join(" "));
  return tokens.every((t) => haystack.includes(t));
}

const filteredCorridors = computed(() => {
  if (!normalizeSearchText(query.value)) return isSearchOnly.value ? [] : visibleCorridors.value;
  if (pref.value === "3101" && tjAllRoutes.value.length > 0) {
    return tjAllRoutes.value
      .filter((r) => matchesSearchQuery(query.value, [r.code, r.name, r.desc]))
      .map((r) => tjRouteToCorridor(r, tjRouteCategoryLabel(r.code, r.desc)));
  }
  return visibleCorridors.value.filter((c) => {
    const code = corridorCode(c);
    const badge = corridorBadgeLabel(code, pref.value);
    const name = corridorDisplayName(c);
    const via = corridorDisplayVia(c) ?? "";
    const group = resolveCorridorGroup(c, pref.value);
    return matchesSearchQuery(query.value, [name, via, code, badge, group, c.origin, c.toward]);
  });
});

const corridorGroups = computed(() => {
  const list = filteredCorridors.value;
  if (list.length === 0) return [];
  const known = mergeGroupNames(defaultCityGroups(pref.value), customCityGroups.value);
  const nameByKey = new Map<string, string>();
  const order: string[] = [];
  for (const name of known) {
    const key = name.toLowerCase();
    if (!nameByKey.has(key)) {
      nameByKey.set(key, name);
      order.push(key);
    }
  }
  const buckets = new Map<string, Corridor[]>();
  const ungrouped: Corridor[] = [];
  for (const c of list) {
    const rawGroup = resolveCorridorGroup(c, pref.value);
    if (!rawGroup) {
      ungrouped.push(c);
      continue;
    }
    const key = rawGroup.toLowerCase();
    if (!nameByKey.has(key)) {
      nameByKey.set(key, rawGroup);
      order.push(key);
    }
    const bucket = buckets.get(key);
    if (bucket) bucket.push(c);
    else buckets.set(key, [c]);
  }
  const named = order
    .map((key) => ({
      key,
      label: nameByKey.get(key) ?? key,
      corridors: buckets.get(key) ?? [],
    }))
    .filter((g) => g.corridors.length > 0);
  if (named.length === 0) {
    return [{ key: "all", label: "", corridors: list }];
  }
  if (ungrouped.length > 0) {
    named.push({ key: "ungrouped", label: "", corridors: ungrouped });
  }
  return named;
});

const matchedStops = computed(() => {
  if (!normalizeSearchText(query.value)) return [];
  const cfg = combinedTrackingConfig.value;
  const hideCombined = hideCombinedForCurrentCity.value;
  const results: BusStop[] = [];
  for (const s of stops.value) {
    if (hideCombined) {
      if (cfg && s.sh_id.startsWith(cfg.stopPrefix)) continue;
      if (stopBadgesFor(s).length === 0) continue;
    }
    if (matchesSearchQuery(query.value, [s.sh_name, ...s.corridors])) {
      results.push(s);
      if (results.length >= 20) break;
    }
  }
  return results;
});

function busCountFor(c: Corridor): number {
  const key = corridorKey(c);
  return (
    lookupCorridorValue(busCountsByCorridor.value, key) ??
    lookupCorridorValue(busCountsByCorridor.value, corridorCode(c)) ??
    0
  );
}

function stopCountFor(c: Corridor): number {
  const key = corridorKey(c);
  return (
    lookupCorridorValue(stopCountsByCorridor.value, key) ??
    lookupCorridorValue(stopCountsByCorridor.value, corridorCode(c)) ??
    0
  );
}

function swatchColor(c: Corridor): string {
  return normalizeColor(c.color) ?? "#0284c7";
}

function stopBadgesFor(stop: BusStop): { code: string; color: string; city?: CityId }[] {
  const hidden = hiddenCombinedCorridorKeys.value;
  const map = new Map<string, { color: string; city?: CityId }>();
  for (let i = 0; i < stop.corridors.length; i++) {
    const code = stop.corridors[i].trim().toUpperCase();
    if (!code || isMergedCorridorCode(code, pref.value)) continue;
    const canonical = resolveCorridorAlias(corridors.value, code) || code;
    if (hidden.has(code) || hidden.has(canonical) || map.has(canonical)) continue;
    const color =
      lookupCorridorValue(corridorColors.value, canonical) ??
      lookupCorridorValue(corridorColors.value, code) ??
      stop.corridorColors[i] ??
      "#64748b";
    map.set(canonical, { color });
  }
  for (const extra of extraStopRoutes(stop, pref.value)) {
    const extraKey = resolveCorridorAlias(corridors.value, extra.code) || extra.code;
    if (hidden.has(extra.code) || hidden.has(extraKey)) continue;
    if (!map.has(extraKey)) {
      const isLocal = Boolean(findCorridorByCode(corridors.value, extraKey));
      map.set(extraKey, {
        color:
          lookupCorridorValue(corridorColors.value, extraKey) ??
          lookupCorridorValue(corridorColors.value, extra.code) ??
          extra.color,
        city: isLocal ? undefined : extra.city,
      });
    }
  }
  return Array.from(map.entries())
    .sort((a, b) => compareCorridorCodes(a[0], b[0]))
    .map(([code, item]) => ({ code, color: item.color, city: item.city }));
}

function onSelectStop(stop: BusStop, preferredCode?: string, targetCity?: CityId) {
  if (preferredCode && targetCity) {
    goCorridor(preferredCode, targetCity);
    return;
  }
  if (pref.value === "3101" && !preferredCode) {
    goStop(stop.sh_id);
    return;
  }
  const badges = stopBadgesFor(stop);
  const target = preferredCode ?? badges[0]?.code ?? stop.kor;
  if (!target || isMergedCorridorCode(target, pref.value)) return;
  goCorridor(target);
  emit("selectStop", { code: target, stopId: stop.sh_id });
}
</script>

<template>
  <section
    class="corridor-list"
    :class="{ 'search-only-empty': isSearchOnly && !normalizedQuery && !loadError }"
  >
    <div class="search-wrap">
      <div class="search-box">
        <svg class="search-icon" viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="11" cy="11" r="7" />
          <path d="M20 20l-3.5-3.5" />
        </svg>
        <input
          v-model="query"
          type="search"
          class="search-input"
          placeholder="Cari rute atau halte"
          aria-label="Cari rute atau halte"
        />
        <button
          v-if="query"
          type="button"
          class="clear-btn"
          aria-label="Hapus pencarian"
          @click="query = ''"
        >
          ×
        </button>
      </div>
    </div>

    <div v-if="!isSearchOnly || normalizedQuery || loadError || Boolean(transitMap)" class="list-scroll">
      <button
        v-if="showAllRoutesButton && !normalizedQuery"
        type="button"
        class="all-routes-btn"
        @click="goAll()"
      >
        <span class="info">
          <span class="name">Semua Rute</span>
          <span class="meta">Lacak seluruh koridor dan armada</span>
        </span>
      </button>

      <a
        v-if="transitMap && !normalizedQuery"
        class="transit-map-btn"
        :href="transitMap.href"
        target="_blank"
        rel="noopener noreferrer"
      >
        <span class="info">
          <span class="name">Peta Transportasi Umum</span>
          <span class="meta">{{ transitMap.meta }}</span>
        </span>
      </a>

      <template v-for="group in corridorGroups" :key="group.key">
        <p v-if="group.label" class="group-label">{{ group.label }}</p>
        <ul class="card-group">
          <li v-for="c in group.corridors" :key="`${c.id}-${corridorKey(c)}`" class="card-row">
            <button
              type="button"
              class="corridor-item"
              @click="goCorridor(corridorKey(c))"
            >
              <span
                class="route-block"
                :style="{ background: swatchColor(c), color: contrastText(swatchColor(c)) }"
              >
                {{ corridorBadgeLabel(corridorCode(c), pref) }}
              </span>
              <span class="info">
                <span class="name">{{ corridorDisplayName(c) }}</span>
                <span v-if="corridorDisplayVia(c)" class="via">{{ corridorDisplayVia(c) }}</span>
                <span class="meta">
                  {{ busCountFor(c) }} armada | {{ stopCountFor(c) }} pemberhentian
                </span>
              </span>
            </button>
          </li>
        </ul>
      </template>

      <template v-if="matchedStops.length > 0">
        <p class="section-label">Halte</p>
        <ul class="card-group">
          <li v-for="s in matchedStops" :key="s.sh_id" class="card-row">
            <div class="stop-match-row">
              <button
                type="button"
                class="stop-match-btn"
                @click="onSelectStop(s)"
              >
                <span class="stop-match-name">{{
                  pref === "3101" && (s.isHalte || s.corridors.some(isMainBrtCorridor)) && !/\s-\s*brt$/i.test(s.sh_name.trim())
                    ? `${s.sh_name.trim()} - BRT`
                    : s.sh_name
                }}</span>
              </button>
              <div class="stop-match-badges">
                <button
                  v-for="b in stopBadgesFor(s)"
                  :key="b.code"
                  type="button"
                  class="mini-badge"
                  :style="{ background: b.color, color: contrastText(b.color) }"
                  @click.stop="onSelectStop(s, b.code, b.city)"
                >
                  {{ corridorBadgeForKey(corridors, b.code, pref) }}
                </button>
              </div>
            </div>
          </li>
        </ul>
      </template>

      <div
        v-if="filteredCorridors.length === 0 && matchedStops.length === 0 && (!isSearchOnly || Boolean(normalizedQuery) || Boolean(loadError))"
        class="empty-state"
      >
        <template v-if="loadError && !normalizedQuery">
          <p class="load-err-msg">{{ loadError }}</p>
          <button type="button" class="retry-btn" @click="store.retryLoadCity()">
            Coba lagi
          </button>
        </template>
        <template v-else>
          {{ loadingCorridors && !normalizedQuery ? "Memuat rute…" : "Tidak ada rute atau halte yang cocok" }}
        </template>
      </div>
    </div>
  </section>
</template>

<style scoped>
.corridor-list {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
  color: var(--text-primary);
}
.corridor-list.search-only-empty {
  height: auto;
}
.corridor-list.search-only-empty .list-scroll {
  padding-bottom: 14px;
}
.corridor-list.search-only-empty .transit-map-btn {
  margin-bottom: 0;
}
.search-wrap {
  padding: 12px 14px;
  flex-shrink: 0;
}
.search-box {
  display: flex;
  align-items: center;
  gap: 9px;
  background: var(--bg-surface);
  border-radius: 14px;
  padding: 0 12px;
  height: 42px;
  box-sizing: border-box;
  border: 1px solid var(--border-subtle);
  transition: border-color 140ms ease;
}
.search-box:focus-within {
  border-color: var(--border-hover);
}
.search-icon {
  color: var(--text-muted);
  flex-shrink: 0;
}
.search-input {
  flex: 1;
  min-width: 0;
  border: none;
  background: transparent;
  color: var(--text-primary);
  font: inherit;
  font-size: 0.9rem;
  outline: none;
}
.search-input::placeholder {
  color: var(--text-muted);
}
.search-input::-webkit-search-cancel-button {
  display: none;
}
.clear-btn {
  appearance: none;
  border: none;
  background: transparent;
  color: var(--text-muted);
  font-size: 1.15rem;
  line-height: 1;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  border-radius: 6px;
  padding: 0;
  cursor: pointer;
  transition: color 140ms ease, background-color 140ms ease;
}
.clear-btn:hover {
  color: var(--text-strong);
  background: var(--menu-hover);
}
.list-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  -webkit-overflow-scrolling: touch;
  overscroll-behavior: contain;
  padding: 0 14px 16px;
  scrollbar-width: thin;
  scrollbar-color: var(--scroll-thumb) transparent;
}
.list-scroll::-webkit-scrollbar {
  width: 6px;
}
.list-scroll::-webkit-scrollbar-track {
  background: transparent;
}
.list-scroll::-webkit-scrollbar-thumb {
  background: var(--scroll-thumb);
  border-radius: 999px;
}
.all-routes-btn {
  width: 100%;
  appearance: none;
  background: var(--bg-accent-card);
  border: 1px solid var(--border-subtle);
  border-radius: 14px;
  color: inherit;
  font: inherit;
  text-align: left;
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 12px 14px;
  margin-bottom: 10px;
  box-sizing: border-box;
  cursor: pointer;
  transition: background-color 140ms ease, border-color 140ms ease;
}
.all-routes-btn:hover {
  background: var(--bg-accent-card-hover);
  border-color: var(--border-hover);
}
.transit-map-btn {
  width: 100%;
  background: var(--city-accent);
  border: 1px solid transparent;
  border-radius: 14px;
  color: var(--city-accent-fg);
  text-decoration: none;
  font: inherit;
  text-align: left;
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 12px 14px;
  margin-bottom: 10px;
  box-sizing: border-box;
  cursor: pointer;
  transition: background-color 140ms ease;
}
.transit-map-btn:hover {
  background: var(--city-accent-hover);
}
.transit-map-btn .name {
  color: var(--city-accent-fg);
  font-weight: 700;
}
.transit-map-btn .meta {
  color: var(--city-accent-fg);
  opacity: 0.78;
}
.card-group {
  list-style: none;
  margin: 0;
  padding: 0;
  background: var(--bg-surface);
  border: 1px solid var(--border-subtle);
  border-radius: 14px;
  overflow: hidden;
}
.card-group + .card-group {
  margin-top: 12px;
}
.card-row + .card-row {
  border-top: 1px solid var(--border-subtle);
}
.corridor-item {
  width: 100%;
  appearance: none;
  border: none;
  background: transparent;
  color: inherit;
  font: inherit;
  text-align: left;
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 11px 14px 11px 11px;
  cursor: pointer;
  transition: background-color 140ms ease;
}
.corridor-item:hover {
  background: var(--bg-surface-hover);
}
.route-block {
  min-width: 44px;
  height: 44px;
  padding: 0 6px;
  box-sizing: border-box;
  border-radius: 10px;
  font-size: 1.15rem;
  font-weight: 700;
  line-height: 1;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}
.info {
  display: flex;
  flex-direction: column;
  gap: 3px;
  flex: 1;
  min-width: 0;
}
.name {
  font-size: 0.94rem;
  font-weight: 500;
  line-height: 1.3;
  color: var(--text-primary);
}
.via {
  font-size: 0.78rem;
  font-weight: 400;
  line-height: 1.25;
  color: var(--text-secondary);
}
.meta {
  font-size: 0.78rem;
  line-height: 1.25;
  color: var(--text-muted);
  font-variant-numeric: tabular-nums;
}
.group-label {
  margin: 14px 4px 8px;
  font-size: 0.84rem;
  font-weight: 700;
  color: var(--text-secondary);
  letter-spacing: -0.01em;
}
.group-label:first-child {
  margin-top: 2px;
}
.section-label {
  margin: 14px 4px 8px;
  font-size: 0.76rem;
  font-weight: 600;
  color: var(--text-muted);
  text-transform: uppercase;
  letter-spacing: 0.04em;
}
.stop-match-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 10px 14px;
  transition: background-color 140ms ease;
}
.stop-match-row:hover {
  background: var(--bg-surface-hover);
}
.stop-match-btn {
  flex: 1;
  min-width: 0;
  appearance: none;
  border: none;
  background: transparent;
  color: inherit;
  font: inherit;
  text-align: left;
  padding: 0;
  cursor: pointer;
}
.stop-match-name {
  font-size: 0.88rem;
  color: var(--text-primary);
}
.stop-match-badges {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
  flex-shrink: 0;
}
.mini-badge {
  appearance: none;
  border: none;
  box-sizing: border-box;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 24px;
  height: 20px;
  padding: 0 6px;
  border-radius: 6px;
  font-size: 0.7rem;
  font-weight: 700;
  line-height: 1;
  cursor: pointer;
}
.empty-state {
  padding: 28px 12px;
  text-align: center;
  font-size: 0.86rem;
  color: var(--text-muted);
}
.load-err-msg {
  margin: 0 0 12px;
  color: var(--err-text);
  font-weight: 600;
}
.retry-btn {
  appearance: none;
  border: 1px solid var(--border-strong);
  background: var(--bg-surface);
  color: var(--text-strong);
  font-family: inherit;
  font-size: 0.84rem;
  font-weight: 700;
  padding: 8px 16px;
  border-radius: 8px;
  cursor: pointer;
}
.retry-btn:hover {
  background: var(--bg-surface-hover);
  border-color: var(--border-hover);
}
@media (max-width: 768px) {
  .search-box {
    height: 46px;
  }
  .search-input {
    font-size: 16px;
  }
  .clear-btn {
    width: 34px;
    height: 34px;
  }
}
</style>
