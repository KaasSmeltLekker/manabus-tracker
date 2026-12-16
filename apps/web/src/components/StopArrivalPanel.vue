<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, watch } from "vue";
import { storeToRefs } from "pinia";
import { goBackFromStop, goCorridor } from "../router";
import {
  contrastText,
  corridorBadgeForKey,
  isMainBrtCorridor,
  stopServingCorridors,
  useBusStore,
} from "../stores/buses";

const props = defineProps<{
  stopId: string;
  activeBusId?: string | null;
}>();

const emit = defineEmits<{
  focusBus: [id: string];
  recenterStop: [id: string];
}>();

const store = useBusStore();
const {
  pref,
  corridors,
  stops,
  tjAllStops,
  corridorColors,
  selectedStop,
  tjStopArrivals,
  loadingTjStopArrivals,
} = storeToRefs(store);

const stop = computed(() =>
  selectedStop.value?.sh_id.toLowerCase() === props.stopId.toLowerCase() ? selectedStop.value : null,
);

const stopDisplayName = computed(() => {
  const s = stop.value;
  if (!s) return "Memuat halte…";
  const name = s.sh_name.trim();
  const isBrt =
    pref.value === "3101" &&
    (s.isHalte === true ||
      isMainBrtCorridor(s.kor) ||
      s.corridors.some((c) => isMainBrtCorridor(c)));
  if (isBrt && !/\s-\s*brt$/i.test(name)) {
    return `${name} - BRT`;
  }
  return name;
});

const servingBadges = computed(() => {
  if (!stop.value) return [];
  const sourceStops = pref.value === "3101" ? tjAllStops.value : stops.value;
  return stopServingCorridors(stop.value, sourceStops, corridorColors.value, pref.value, corridors.value);
});

let pollTimer: ReturnType<typeof setInterval> | null = null;

function onVisibilityChange() {
  if (typeof document !== "undefined" && document.visibilityState === "visible") {
    void store.fetchTjStopArrivals(props.stopId);
  }
}

onMounted(() => {
  void store.fetchTjStopArrivals(props.stopId);
  pollTimer = setInterval(() => {
    if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
    void store.fetchTjStopArrivals(props.stopId);
  }, 10_000);
  if (typeof document !== "undefined") {
    document.addEventListener("visibilitychange", onVisibilityChange);
  }
});

watch(
  () => props.stopId,
  (next) => {
    void store.fetchTjStopArrivals(next);
  },
);

onBeforeUnmount(() => {
  if (pollTimer !== null) {
    clearInterval(pollTimer);
    pollTimer = null;
  }
  if (typeof document !== "undefined") {
    document.removeEventListener("visibilitychange", onVisibilityChange);
  }
});

function formatDistance(meters: number): string {
  if (meters < 1000) {
    return `${Math.max(10, Math.round(meters / 10) * 10)} m`;
  }
  return `${(meters / 1000).toFixed(1).replace(".", ",")} km`;
}
</script>

<template>
  <section class="stop-panel">
    <div class="panel-top">
      <div class="top-actions">
        <button type="button" class="back-btn" @click="goBackFromStop()">
          <svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M15.5 10H4.5M9.5 5l-5 5 5 5" />
          </svg>
          <span>Kembali</span>
        </button>

        <button
          type="button"
          class="recenter-btn"
          aria-label="Fokus ke halte"
          title="Fokus ke halte"
          @click="emit('recenterStop', stopId)"
        >
          <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor" aria-hidden="true">
            <path d="M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8zm8.94 3A8.994 8.994 0 0 0 13 3.06V1h-2v2.06A8.994 8.994 0 0 0 3.06 11H1v2h2.06A8.994 8.994 0 0 0 11 20.94V23h2v-2.06A8.994 8.994 0 0 0 20.94 13H23v-2h-2.06zM12 19a7 7 0 1 1 0-14 7 7 0 0 1 0 14z" />
          </svg>
        </button>
      </div>

      <div class="stop-heading">
        <div class="stop-eyebrow">Kedatangan halte</div>
        <h2 class="stop-title">{{ stopDisplayName }}</h2>
      </div>

      <div v-if="servingBadges.length > 0" class="stop-badges-row">
        <div class="badge-list">
          <button
            v-for="b in servingBadges"
            :key="b.code"
            type="button"
            class="route-pill"
            :style="{ background: b.color, color: contrastText(b.color) }"
            @click="goCorridor(b.code, b.city)"
          >
            {{ corridorBadgeForKey(corridors, b.code, pref) }}
          </button>
        </div>
      </div>
    </div>

    <div class="arrival-scroll">
      <p class="eta-disclaimer">
        *) Estimasi waktu tiba bersifat perkiraan dan dapat berubah sesuai kondisi lalu lintas.
      </p>

      <div
        v-if="!stop || (tjStopArrivals.length === 0 && loadingTjStopArrivals)"
        class="state-box"
      >
        Memuat estimasi kedatangan…
      </div>

      <div v-else-if="tjStopArrivals.length === 0" class="state-box">
        <p class="state-title">Belum ada bus menuju halte ini</p>
        <p class="state-sub">
          Estimasi muncul saat armada aktif mengirimkan prediksi tiba ke halte ini.
        </p>
      </div>

      <ul v-else class="arrival-list">
        <li v-for="item in tjStopArrivals" :key="item.bus_id" class="arrival-row">
          <button
            type="button"
            class="arrival-card"
            :class="{ active: item.bus_id === activeBusId }"
            @click="emit('focusBus', item.bus_id)"
          >
            <span
              class="arrival-bar"
              :style="{
                background: item.color,
                color: contrastText(item.color),
              }"
            >
              {{ corridorBadgeForKey(corridors, item.corridor, pref) }}
            </span>

            <span class="arrival-eta">
              <span class="eta-value">
                {{ item.is_arriving_now ? "< 1" : item.eta_minutes }}
                <span class="eta-unit">mnt</span>
              </span>
              <span class="fleet-tag">{{ item.bus_name }}</span>
            </span>

            <span class="arrival-info">
              <span class="info-top">
                <span v-if="item.segment_text" class="info-seg" :title="item.segment_text">
                  {{ item.segment_text }}
                </span>
                <span class="dist-tag">{{ formatDistance(item.distance_m) }}</span>
              </span>
              <span v-if="item.destination" class="info-dest" :title="item.destination">
                Arah {{ item.destination }}
              </span>
            </span>
          </button>
        </li>
      </ul>
    </div>
  </section>
</template>

<style scoped>
.stop-panel {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
  color: var(--text-primary);
}
.panel-top {
  padding: 10px 12px 10px;
  flex-shrink: 0;
  border-bottom: 1px solid var(--border-subtle);
}
.top-actions {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin-bottom: 6px;
}
.back-btn {
  appearance: none;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font: inherit;
  font-size: 0.88rem;
  font-weight: 600;
  padding: 4px 8px 4px 2px;
  margin-left: -2px;
  border-radius: 8px;
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  transition: background-color 140ms ease, color 140ms ease;
}
.back-btn:hover {
  color: var(--text-strong);
  background: var(--bg-surface-hover);
}
.recenter-btn {
  appearance: none;
  box-sizing: border-box;
  width: 30px;
  height: 30px;
  border-radius: 9px;
  border: 1px solid var(--border-strong);
  background: var(--bg-recenter);
  color: var(--text-secondary);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
}
.recenter-btn:hover {
  background: var(--bg-recenter-hover);
  color: var(--text-strong);
  border-color: var(--border-hover);
}
.stop-heading {
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.stop-eyebrow {
  font-size: 0.74rem;
  font-weight: 600;
  color: var(--text-muted);
}
.stop-title {
  margin: 0;
  font-size: 1.04rem;
  font-weight: 700;
  line-height: 1.28;
  color: var(--text-strong);
}
.stop-badges-row {
  margin-top: 8px;
  display: flex;
  align-items: flex-start;
  gap: 6px;
}
.badge-list {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
  min-width: 0;
}
.route-pill {
  appearance: none;
  border: none;
  font-family: inherit;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  box-sizing: border-box;
  min-width: 26px;
  height: 22px;
  padding: 0 7px;
  border-radius: 6px;
  font-size: 0.72rem;
  font-weight: 700;
  line-height: 1;
  cursor: pointer;
  transition: opacity 140ms ease, transform 120ms ease;
}
.route-pill:hover {
  opacity: 0.9;
}
.route-pill:active {
  transform: scale(0.95);
}
.arrival-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  -webkit-overflow-scrolling: touch;
  overscroll-behavior: contain;
  padding: 10px 12px 14px;
  scrollbar-width: thin;
  scrollbar-color: var(--scroll-thumb) transparent;
}
.arrival-scroll::-webkit-scrollbar {
  width: 6px;
}
.arrival-scroll::-webkit-scrollbar-track {
  background: transparent;
}
.arrival-scroll::-webkit-scrollbar-thumb {
  background: var(--scroll-thumb);
  border-radius: 999px;
}
.eta-disclaimer {
  margin: 0 0 8px;
  font-size: 0.71rem;
  line-height: 1.38;
  color: var(--text-muted);
}
.state-box {
  padding: 20px 12px;
  text-align: center;
  color: var(--text-muted);
  font-size: 0.84rem;
}
.state-title {
  margin: 0;
  font-size: 0.88rem;
  font-weight: 600;
  color: var(--text-secondary);
}
.state-sub {
  margin: 5px 0 0;
  font-size: 0.76rem;
  line-height: 1.4;
  color: var(--text-muted);
}
.arrival-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 7px;
}
.arrival-row {
  margin: 0;
  padding: 0;
}
.arrival-card {
  width: 100%;
  appearance: none;
  box-sizing: border-box;
  background: var(--bg-surface);
  border: 1px solid var(--border-subtle);
  border-radius: 12px;
  padding: 8px 10px 8px 8px;
  color: inherit;
  font: inherit;
  text-align: left;
  display: flex;
  align-items: stretch;
  gap: 10px;
  cursor: pointer;
  transition: background-color 140ms ease, border-color 140ms ease;
}
.arrival-card:hover {
  background: var(--bg-surface-hover);
}
.arrival-card.active {
  background: var(--bg-surface-active);
  border-color: var(--active-ring-border);
}
.arrival-bar {
  width: 40px;
  min-height: 48px;
  align-self: stretch;
  border-radius: 9px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  font-size: 0.82rem;
  font-weight: 700;
  line-height: 1;
  flex-shrink: 0;
  padding: 0 4px;
  box-sizing: border-box;
}
.arrival-eta {
  width: 66px;
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 4px;
}
.eta-value {
  font-size: 1.08rem;
  font-weight: 700;
  line-height: 1.1;
  color: var(--text-strong);
  font-variant-numeric: tabular-nums;
}
.eta-unit {
  font-size: 0.74rem;
  font-weight: 500;
  color: var(--text-secondary);
  margin-left: 2px;
}
.fleet-tag {
  font-size: 0.72rem;
  font-weight: 600;
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.arrival-info {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 2px;
}
.info-top {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  font-size: 0.8rem;
  font-weight: 700;
  color: var(--text-strong);
  font-variant-numeric: tabular-nums;
}
.dist-tag {
  margin-left: auto;
  flex-shrink: 0;
  font-size: 0.72rem;
  font-weight: 600;
  color: var(--text-muted);
}
.info-seg,
.info-dest {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.info-seg {
  font-size: 0.76rem;
  color: var(--text-primary);
  line-height: 1.3;
}
.info-dest {
  font-size: 0.72rem;
  color: var(--text-muted);
  line-height: 1.3;
}
</style>
