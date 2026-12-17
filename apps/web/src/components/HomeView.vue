<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { storeToRefs } from "pinia";
import { assetUrl } from "../config";
import { prefetchMapStyle } from "../mapStyle";
import { CITY_PREF, currentRoute, goAdmin, goCity, goHome, goRegion, type CityId } from "../router";
import { useBusStore } from "../stores/buses";
import { clearShortcuts, shortcutCities } from "../stores/shortcuts";
import {
  getRegionById,
  OPERATORS,
  REGIONS,
  type Operator,
  type RegionId,
} from "../stores/transitHelpers";

const HOMEPAGE_NOTE = "Made by Keju 🧀 with love <3";
const logoUrl = assetUrl("logo.png");

const store = useBusStore();
const { jakartaOnly } = storeToRefs(store);
const secretTaps: number[] = [];
const cityQuery = ref("");

onMounted(() => {
  void store.fetchSiteConfig("3101");
});

function isCityPaused(city: CityId): boolean {
  return jakartaOnly.value && city !== "jakarta";
}

const activeRegion = computed(() =>
  currentRoute.value.name === "region" ? getRegionById(currentRoute.value.region) : null,
);

const regionLabels = Object.fromEntries(
  REGIONS.map((r) => [r.id, r.label]),
) as Record<RegionId, string>;

const operatorsByRegion = computed(() => {
  const map = {} as Record<RegionId, Operator[]>;
  for (const r of REGIONS) map[r.id] = [];
  for (const op of OPERATORS) map[op.region].push(op);
  return map;
});

function regionSubtitle(id: RegionId): string {
  const list = operatorsByRegion.value[id];
  return `${list.length} kota`;
}

const regionOperators = computed<Operator[]>(() =>
  activeRegion.value ? operatorsByRegion.value[activeRegion.value.id] : [],
);

const matchingCities = computed<Operator[]>(() => {
  const q = cityQuery.value.trim().toLowerCase();
  const base = activeRegion.value ? regionOperators.value : OPERATORS;
  if (!q) return base;
  return base.filter(
    (op) =>
      op.label.toLowerCase().includes(q) ||
      op.name.toLowerCase().includes(q) ||
      op.city.toLowerCase().includes(q) ||
      op.shortCode.toLowerCase().includes(q) ||
      regionLabels[op.region].toLowerCase().includes(q),
  );
});

const showSearch = computed(
  () => !activeRegion.value || regionOperators.value.length > 4,
);

const showRegionsGrid = computed(
  () => REGIONS.length > 1 && !activeRegion.value && !cityQuery.value.trim(),
);

const shortcutOps = computed<Operator[]>(() =>
  shortcutCities.value
    .filter((c) => !isCityPaused(c))
    .map((c) => OPERATORS.find((op) => op.city === c))
    .filter((op): op is Operator => op !== undefined),
);

watch(
  () => currentRoute.value,
  () => {
    cityQuery.value = "";
  },
);

function onBrandTap() {
  if (activeRegion.value) {
    goHome();
    return;
  }
  const now = Date.now();
  secretTaps.push(now);
  while (secretTaps.length > 0 && now - secretTaps[0] > 1800) {
    secretTaps.shift();
  }
  if (secretTaps.length >= 5) {
    secretTaps.length = 0;
    goAdmin();
  }
}

function warmCity(city: CityId) {
  store.prefetchCity(CITY_PREF[city]);
  if (typeof window !== "undefined" && window.matchMedia("(min-width: 769px)").matches) {
    prefetchMapStyle();
    void import("./MapView.vue");
  }
}
</script>

<template>
  <main class="home-view">
    <div class="home-content">
      <div class="home-head">
        <div class="home-brand" @click="onBrandTap()">
          <img class="home-logo" :src="logoUrl" width="38" height="38" alt="ManaBus?" />
          <span class="home-wordmark">ManaBus?</span>
        </div>
        <p class="home-sub">Pelacak transum berbasis web</p>
        <h1 class="home-title">
          {{ activeRegion ? activeRegion.label : REGIONS.length > 1 ? "Pilih Wilayah" : "Pilih Kota" }}
        </h1>
      </div>

      <div v-if="activeRegion || showSearch" class="home-controls">
        <div v-if="activeRegion" class="region-nav">
          <button type="button" class="region-back-btn" @click="goHome()">
            <svg
              viewBox="0 0 20 20"
              width="18"
              height="18"
              fill="none"
              stroke="currentColor"
              stroke-width="2.2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="M15.5 10H4.5M9.5 5l-5 5 5 5" />
            </svg>
            <span>Kembali</span>
          </button>
        </div>

        <input
          v-if="showSearch"
          v-model="cityQuery"
          type="search"
          class="city-search-input"
          :placeholder="
            activeRegion
              ? `Cari kota atau operator di ${activeRegion.label}…`
              : 'Cari kota, kode, atau operator (mis. B, SB, YK, BD, Batik Solo)…'
          "
          aria-label="Cari kota, kode, atau operator"
        />
      </div>

      <section v-if="showRegionsGrid && shortcutOps.length > 0" class="shortcut-card">
        <div class="shortcut-head">
          <span class="shortcut-title">Shortcut</span>
          <button
            type="button"
            class="shortcut-clear"
            aria-label="Hapus shortcut"
            @click="clearShortcuts()"
          >
            ×
          </button>
        </div>
        <div class="shortcut-row">
          <button
            v-for="op in shortcutOps"
            :key="op.pref"
            type="button"
            class="shortcut-pill"
            @mouseenter="warmCity(op.city)"
            @focus="warmCity(op.city)"
            @touchstart.passive="warmCity(op.city)"
            @click="goCity(op.city)"
          >
            <span class="shortcut-code" :style="{ background: op.accent, color: op.accentFg }">{{
              op.shortCode
            }}</span>
            <span class="shortcut-text">
              <span class="shortcut-name">{{ op.label }}</span>
              <span class="shortcut-op">{{ op.name }}</span>
            </span>
            <svg
              class="shortcut-chevron"
              viewBox="0 0 20 20"
              width="16"
              height="16"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="M7.5 5l5 5-5 5" />
            </svg>
          </button>
        </div>
      </section>

      <div v-if="showRegionsGrid" class="city-grid">
        <button
          v-for="region in REGIONS"
          :key="region.id"
          type="button"
          class="city-btn"
          :class="{ 'is-light-btn': region.accentFg === '#0f172a' }"
          :style="{
            '--btn-bg': region.accent,
            '--btn-hover': region.accentHover,
            '--btn-fg': region.accentFg,
          }"
          @click="goRegion(region.id)"
        >
          <span class="city-top">
            <span class="city-name">{{ region.label }}</span>
            <svg
              class="city-chevron"
              viewBox="0 0 20 20"
              width="18"
              height="18"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="M7.5 5l5 5-5 5" />
            </svg>
          </span>
          <span class="city-operator">{{ regionSubtitle(region.id) }}</span>
        </button>
      </div>

      <div v-else-if="matchingCities.length > 0" class="city-grid">
        <button
          v-for="op in matchingCities"
          :key="op.pref"
          type="button"
          class="city-btn"
          :disabled="isCityPaused(op.city)"
          :class="[{ 'is-light-btn': op.accentFg === '#0f172a' }, { 'is-paused-btn': isCityPaused(op.city) }]"
          :style="{
            '--btn-bg': op.accent,
            '--btn-hover': op.accentHover,
            '--btn-fg': op.accentFg,
          }"
          @mouseenter="!isCityPaused(op.city) && warmCity(op.city)"
          @focus="!isCityPaused(op.city) && warmCity(op.city)"
          @touchstart.passive="!isCityPaused(op.city) && warmCity(op.city)"
          @click="!isCityPaused(op.city) && goCity(op.city)"
        >
          <span class="city-top">
            <span class="city-title-group">
              <span class="city-code">{{ op.shortCode }}</span>
              <span class="city-name">{{ op.label }}</span>
            </span>
            <svg
              v-if="!isCityPaused(op.city)"
              class="city-chevron"
              viewBox="0 0 20 20"
              width="18"
              height="18"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="M7.5 5l5 5-5 5" />
            </svg>
          </span>
          <span class="city-operator">{{ isCityPaused(op.city) ? "Coming soon" : op.name }}</span>
        </button>
      </div>

      <p v-else class="home-empty">Tidak ada kota atau operator yang cocok dengan "{{ cityQuery }}".</p>

      <p v-if="HOMEPAGE_NOTE" class="home-note">{{ HOMEPAGE_NOTE }}</p>
    </div>
  </main>
</template>

<style scoped>
.home-view {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  -webkit-overflow-scrolling: touch;
  display: flex;
  align-items: flex-start;
  justify-content: center;
  padding: 28px 18px 36px;
  box-sizing: border-box;
}
.home-content {
  width: 100%;
  max-width: 720px;
  min-width: 0;
  margin: auto 0;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 20px;
}
.home-head {
  text-align: center;
}
.home-brand {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 10px;
  margin-bottom: 8px;
  cursor: pointer;
}
.home-logo {
  width: 38px;
  height: 38px;
  border-radius: 50%;
  object-fit: cover;
  display: block;
  flex-shrink: 0;
}
.home-wordmark {
  font-family: "Montserrat", "Noto Sans", system-ui, sans-serif;
  font-size: 1.25rem;
  font-weight: 700;
  line-height: 1.15;
  color: var(--text-strong);
}
.home-sub {
  margin: 0 0 18px;
  font-size: 0.88rem;
  line-height: 1.4;
  color: var(--text-muted);
}
.home-title {
  margin: 0;
  font-size: 1.75rem;
  font-weight: 700;
  letter-spacing: -0.02em;
  color: var(--text-strong);
}
.home-controls {
  width: 100%;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.region-nav {
  display: flex;
  justify-content: flex-start;
}
.region-back-btn {
  appearance: none;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font: inherit;
  font-size: 0.94rem;
  font-weight: 600;
  padding: 6px 10px 6px 2px;
  border-radius: 8px;
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  transition: background-color 140ms ease, color 140ms ease;
}
.region-back-btn:hover,
.region-back-btn:active {
  background: var(--menu-hover);
  color: var(--text-strong);
}
.city-search-input {
  width: 100%;
  box-sizing: border-box;
  padding: 11px 14px;
  border-radius: 12px;
  border: 1px solid var(--border-subtle);
  background: var(--bg-surface);
  color: var(--text-strong);
  font: inherit;
  font-size: 0.92rem;
  outline: none;
  transition: border-color 140ms ease;
}
.city-search-input:focus {
  border-color: var(--border-hover);
}
.city-grid {
  width: 100%;
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 11px;
}
.city-btn {
  appearance: none;
  box-sizing: border-box;
  width: 100%;
  min-width: 0;
  min-height: 88px;
  overflow: hidden;
  background: var(--btn-bg, var(--bg-surface));
  border: 1px solid transparent;
  border-radius: 14px;
  padding: 15px 17px;
  box-shadow: none;
  color: var(--btn-fg, #ffffff);
  font: inherit;
  text-align: left;
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  align-items: flex-start;
  gap: 10px;
  cursor: pointer;
  transition: opacity 120ms ease;
}
.city-btn:active:not(:disabled) {
  opacity: 0.94;
}
.city-btn.is-paused-btn {
  opacity: 0.56;
  cursor: not-allowed;
  filter: grayscale(0.45);
}
.city-top {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}
.city-title-group {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.city-code {
  font-size: 0.74rem;
  font-weight: 800;
  letter-spacing: 0.04em;
  line-height: 1;
  padding: 4px 7px;
  border-radius: 7px;
  background: rgba(255, 255, 255, 0.2);
  color: inherit;
  white-space: nowrap;
  flex-shrink: 0;
}
.is-light-btn .city-code {
  background: rgba(15, 23, 42, 0.14);
}
.city-name {
  font-size: 1.35rem;
  font-weight: 700;
  line-height: 1.2;
  color: var(--btn-fg, #ffffff);
}
.city-chevron {
  color: rgba(255, 255, 255, 0.88);
  flex-shrink: 0;
}
.is-light-btn .city-chevron {
  color: rgba(15, 23, 42, 0.78);
}
.city-operator {
  width: 100%;
  font-size: 0.77rem;
  font-weight: 500;
  line-height: 1.25;
  opacity: 0.88;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.home-empty {
  margin: 8px 0;
  font-size: 0.9rem;
  color: var(--text-muted);
  text-align: center;
}
.home-note {
  margin: 4px 0 0;
  font-size: 0.84rem;
  line-height: 1.4;
  color: var(--text-muted);
  text-align: center;
}
.shortcut-card {
  width: 100%;
  min-width: 0;
  box-sizing: border-box;
  background: var(--bg-surface);
  border: 1px solid var(--border-subtle);
  border-radius: 16px;
  padding: 14px 16px;
}
.shortcut-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}
.shortcut-title {
  font-size: 1rem;
  font-weight: 700;
  color: var(--text-strong);
}
.shortcut-clear {
  appearance: none;
  border: none;
  background: transparent;
  color: var(--text-muted);
  font: inherit;
  font-size: 1.15rem;
  line-height: 1;
  width: 28px;
  height: 28px;
  border-radius: 8px;
  cursor: pointer;
}
.shortcut-clear:hover {
  background: var(--menu-hover);
  color: var(--text-strong);
}
.shortcut-row {
  margin-top: 10px;
  display: flex;
  gap: 10px;
  overflow-x: auto;
  -webkit-overflow-scrolling: touch;
  scrollbar-width: none;
}
.shortcut-row::-webkit-scrollbar {
  display: none;
}
.shortcut-pill {
  appearance: none;
  flex-shrink: 0;
  display: inline-flex;
  align-items: center;
  gap: 10px;
  padding: 10px 14px;
  border-radius: 14px;
  border: 1px solid var(--border-strong);
  background: var(--bg-app);
  color: var(--text-strong);
  font: inherit;
  text-align: left;
  white-space: nowrap;
  box-shadow: none;
  cursor: pointer;
  transition: border-color 140ms ease;
}
.shortcut-pill:hover {
  border-color: var(--border-hover);
}
.shortcut-code {
  font-size: 0.74rem;
  font-weight: 800;
  letter-spacing: 0.04em;
  line-height: 1;
  padding: 5px 7px;
  border-radius: 7px;
}
.shortcut-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.shortcut-name {
  font-size: 0.95rem;
  font-weight: 700;
  line-height: 1.2;
  color: var(--text-strong);
}
.shortcut-op {
  font-size: 0.78rem;
  line-height: 1.2;
  color: var(--text-muted);
}
.shortcut-chevron {
  color: var(--text-muted);
  flex-shrink: 0;
}

@media (max-width: 560px) {
  .city-grid {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>
