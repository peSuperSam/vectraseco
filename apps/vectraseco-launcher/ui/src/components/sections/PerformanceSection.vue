<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { computed, ref } from "vue";
import { locale, t, translateCode } from "../../i18n";
import type { BenchmarkRow } from "../../types";
import { injectLauncher } from "../../composables/useLauncher";

const { benches, loadBenchmarks, playing } = injectLauncher();

const asking = ref("");
const message = ref("");
async function edit(command: string, args: Record<string, unknown>) {
  try {
    await invoke(command, args);
    message.value = "";
  } catch (e) {
    message.value = translateCode(String(e));
  }
  await loadBenchmarks();
}
function remove(time: string) {
  if (asking.value !== time) {
    asking.value = time;
    return;
  }
  asking.value = "";
  void edit("delete_benchmark", { time });
}

const pickedA = ref("");
const pickedB = ref("");
const routeFilter = ref("");
const hoverIdx = ref<number | null>(null);
const routes = computed(() => [...new Set(benches.value.map((row) => row.route).filter(Boolean))]);
const visibleBenches = computed(() =>
  routeFilter.value ? benches.value.filter((row) => row.route === routeFilter.value) : benches.value,
);
// Newest first: B is the latest run and A the one before it.
const b = computed(() => benches.value.find((row) => row.time_utc === pickedB.value) ?? visibleBenches.value[0] ?? benches.value[0]);
const a = computed(() => benches.value.find((row) => row.time_utc === pickedA.value) ?? visibleBenches.value[1] ?? b.value);

const mismatchWarnings = computed(() => {
  if (!a.value || !b.value || a.value === b.value) return [];
  const warns: string[] = [];
  if (a.value.route !== b.value.route) {
    warns.push(t("performance.warnRoute"));
  }
  const sa = new Map(a.value.settings);
  const sb = new Map(b.value.settings);
  const fgA = sa.get("frame_generation");
  const fgB = sb.get("frame_generation");
  if (fgA && fgB && fgA !== fgB) {
    warns.push(t("performance.warnFg"));
  }
  return warns;
});

const clean = (value: number) => value.toLocaleString(locale.value, { maximumFractionDigits: 1 });
/** Runs of the same setup differ by about this much, so less is no difference. */
const SAME_PERCENT = 2;
const verdict = computed(() => {
  if (!a.value || !b.value) return { text: "", tone: "" };
  const plain = "text-ivory";
  if (a.value === b.value) return { text: t("performance.one", { fps: clean(b.value.average_fps) }), tone: plain };
  if (mismatchWarnings.value.length) return { text: t("performance.cannot"), tone: "text-warn" };
  const from = a.value.average_fps;
  const percent = from ? ((b.value.average_fps - from) / from) * 100 : 0;
  if (Math.abs(percent) < SAME_PERCENT) return { text: t("performance.equal"), tone: plain };
  const values = { percent: clean(Math.abs(percent)), from: clean(from), to: clean(b.value.average_fps) };
  return percent > 0
    ? { text: t("performance.better", values), tone: "text-ok" }
    : { text: t("performance.worse", values), tone: "text-bad" };
});

function onChartMove(event: MouseEvent) {
  const el = event.currentTarget as SVGSVGElement;
  const rect = el.getBoundingClientRect();
  if (!rect.width) return;
  const frac = Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width));
  hoverIdx.value = Math.round(frac * (seconds.value - 1));
}

const metrics = [
  { key: "average_fps", label: "bench.avg", lower: false },
  { key: "low_1_fps", label: "bench.low1", lower: false },
  { key: "p99_ms", label: "bench.p99", lower: true },
  { key: "median_ms", label: "bench.median", lower: true },
] as const;

function delta(key: (typeof metrics)[number]["key"], lower: boolean) {
  const from = a.value?.[key] ?? 0;
  const value = (b.value?.[key] ?? 0) - from;
  const percent = from ? (value / from) * 100 : 0;
  const tone = Math.abs(percent) < 0.5 ? "text-muted" : value < 0 === lower ? "text-ok" : "text-bad";
  return { text: `${value > 0 ? "+" : ""}${value.toFixed(1)} (${percent > 0 ? "+" : ""}${percent.toFixed(1)}%)`, tone };
}

const changes = computed(() => {
  if (!a.value?.settings.length || !b.value?.settings.length) return null;
  const before = new Map(a.value.settings);
  const after = new Map(b.value.settings);
  return [...new Set([...before.keys(), ...after.keys()])]
    .filter((key) => before.get(key) !== after.get(key))
    .map((key) => ({ key, from: before.get(key) ?? "—", to: after.get(key) ?? "—" }));
});

const top = computed(() => Math.max(30, ...(a.value?.curve ?? []), ...(b.value?.curve ?? [])) * 1.05);
const seconds = computed(() => Math.max(2, a.value?.curve.length ?? 0, b.value?.curve.length ?? 0));
function points(row: BenchmarkRow | undefined) {
  return (row?.curve ?? [])
    .map((fps, index) => `${(index / (seconds.value - 1)) * 600},${140 - (fps / top.value) * 140}`)
    .join(" ");
}

function tags(row: BenchmarkRow) {
  const settings = new Map(row.settings);
  return ["resolution", "upscaler", "upscaler_mode", "frame_generation"]
    .map((key) => settings.get(key))
    .filter(Boolean)
    .join(" · ");
}
</script>

<template>
  <section class="flex flex-col gap-4">
    <div>
      <h1 class="font-display text-[34px] leading-tight text-ivory">{{ t("nav.performance") }}</h1>
      <p class="mt-1 text-[13px] text-secondary">{{ t("performance.lead") }}</p>
    </div>
    <p v-if="!benches.length" class="oly-card px-4 py-8 text-center text-[13px] text-secondary">{{ t("bench.empty") }}</p>
    <template v-else>
      <p class="font-display text-[28px] leading-tight" :class="verdict.tone">{{ verdict.text }}</p>
      <div class="grid grid-cols-4 gap-3">
        <div v-for="metric in metrics" :key="metric.key" class="oly-stat-card px-3.5 py-3 tabular-nums">
          <p class="text-[13px] font-medium text-muted">{{ t(metric.label) }}</p>
          <p class="font-display mt-1 text-[28px] leading-none text-ivory">{{ b?.[metric.key].toFixed(1) }}</p>
          <p class="mt-1 text-[13px]" :class="delta(metric.key, metric.lower).tone">{{ delta(metric.key, metric.lower).text }}</p>
        </div>
      </div>

      <div v-if="mismatchWarnings.length" class="flex flex-wrap items-center gap-2 rounded-xl border border-warn/40 bg-warn/10 px-3.5 py-2 text-[13px] text-warn">
        <span>{{ mismatchWarnings.join(" · ") }}</span>
      </div>

      <div v-if="a?.curve.length || b?.curve.length" class="oly-card p-4">
        <div class="flex flex-wrap items-center justify-between gap-2 text-[13px] text-secondary">
          <p>{{ t("performance.curve") }} · <span>A ┄</span> <span class="text-gold">B ─</span></p>
          <p v-if="hoverIdx !== null" class="tabular-nums text-[13px] text-ivory">
            {{ hoverIdx }}s · A {{ a?.curve[hoverIdx]?.toFixed(1) ?? "—" }} · B {{ b?.curve[hoverIdx]?.toFixed(1) ?? "—" }} FPS
          </p>
        </div>
        <div class="mt-2 flex gap-2">
          <div class="flex flex-col justify-between text-right text-[12px] tabular-nums text-muted">
            <span>{{ Math.round(top) }}</span>
            <span>{{ Math.round(top / 2) }}</span>
            <span>0</span>
          </div>
          <svg
            viewBox="0 0 600 140"
            preserveAspectRatio="none"
            class="h-36 flex-1 cursor-crosshair"
            role="img"
            :aria-label="t('performance.curve')"
            @mousemove="onChartMove"
            @mouseleave="hoverIdx = null"
          >
            <line v-for="n in 3" :key="n" x1="0" x2="600" :y1="n * 35" :y2="n * 35" stroke="#2e224a" />
            <polyline :points="points(a)" fill="none" stroke="#c3b4d1" stroke-width="1" stroke-dasharray="3 3" vector-effect="non-scaling-stroke" />
            <polyline :points="points(b)" fill="none" stroke="var(--color-gold)" stroke-width="1.5" vector-effect="non-scaling-stroke" />
            <line
              v-if="hoverIdx !== null"
              :x1="(hoverIdx / (seconds - 1)) * 600"
              :x2="(hoverIdx / (seconds - 1)) * 600"
              y1="0"
              y2="140"
              stroke="#ffd27d"
              stroke-opacity="0.55"
              stroke-width="1"
              vector-effect="non-scaling-stroke"
            />
          </svg>
        </div>
        <div class="mt-1 flex justify-between pl-6 text-[12px] tabular-nums text-muted">
          <span>0s</span>
          <span>{{ Math.round((seconds - 1) / 2) }}s</span>
          <span>{{ seconds - 1 }}s</span>
        </div>
      </div>

      <div v-if="routes.length > 1" class="flex flex-wrap items-center gap-1.5 text-[13px]">
        <button
          class="rounded-full border px-2.5 py-0.5"
          :class="!routeFilter ? 'border-gold/60 bg-gold/15 text-ivory' : 'border-line text-muted hover:text-ivory'"
          @click="routeFilter = ''"
        >
          {{ t("performance.allRoutes") }}
        </button>
        <button
          v-for="r in routes"
          :key="r"
          class="rounded-full border px-2.5 py-0.5"
          :class="routeFilter === r ? 'border-gold/60 bg-gold/15 text-ivory' : 'border-line text-muted hover:text-ivory'"
          @click="routeFilter = r"
        >
          {{ r }}
        </button>
      </div>

      <div class="oly-card p-4 text-[13px]">
        <h2 class="font-semibold text-ivory">{{ t("performance.diff") }}</h2>
        <p v-if="changes === null" class="mt-1 text-muted">{{ t("performance.noSettings") }}</p>
        <p v-else-if="!changes.length" class="mt-1 text-muted">{{ t("performance.same") }}</p>
        <p v-for="change in changes ?? []" :key="change.key" class="mt-1 text-secondary">
          {{ change.key }}: {{ change.from }} → <span class="text-gold">{{ change.to }}</span>
        </p>
      </div>

      <div class="oly-card overflow-x-auto">
        <table class="w-full border-collapse text-left text-[13px] tabular-nums">
          <thead>
            <tr class="border-b border-line text-[13px] uppercase tracking-wider text-muted">
              <th class="px-3 py-2 font-normal">A</th>
              <th class="px-1 py-2 font-normal">B</th>
              <th class="px-3 py-2 font-normal">{{ t("bench.time") }}</th>
              <th class="px-3 py-2 font-normal">{{ t("bench.route") }}</th>
              <th class="px-3 py-2 font-normal">{{ t("bench.avg") }}</th>
              <th class="px-3 py-2 font-normal">{{ t("bench.low1") }}</th>
              <th />
            </tr>
          </thead>
          <tbody>
            <tr v-for="row in visibleBenches" :key="row.time_utc" class="border-t border-line hover:bg-elevated/40">
              <td class="px-3 py-2">
                <input type="radio" name="run-a" :checked="row === a" :aria-label="`A ${row.time_utc}`" @change="pickedA = row.time_utc" />
              </td>
              <td class="px-1 py-2">
                <input type="radio" name="run-b" :checked="row === b" :aria-label="`B ${row.time_utc}`" @change="pickedB = row.time_utc" />
              </td>
              <td class="px-3 py-2 text-ivory">
                <input
                  :value="row.name"
                  maxlength="40"
                  class="block w-40 rounded border border-transparent bg-transparent text-ivory hover:border-line focus:border-line"
                  :placeholder="t('performance.name')"
                  :aria-label="`${t('performance.name')} ${row.time_utc}`"
                  @change="edit('rename_benchmark', { time: row.time_utc, name: ($event.target as HTMLInputElement).value })"
                />
                {{ row.time_utc }}
                <span class="block text-[12px] text-muted">{{ tags(row) }}</span>
              </td>
              <td class="px-3 py-2 text-secondary">{{ row.route || "—" }}</td>
              <td class="px-3 py-2">{{ row.average_fps.toFixed(1) }}</td>
              <td class="px-3 py-2">{{ row.low_1_fps.toFixed(1) }}</td>
              <td class="px-3 py-2">
                <button
                  :class="asking === row.time_utc ? 'text-bad' : 'text-muted hover:text-ivory'"
                  :disabled="playing"
                  :aria-label="`${t('performance.delete')} ${row.time_utc}`"
                  @click="remove(row.time_utc)"
                  @blur="asking = ''"
                >
                  {{ asking === row.time_utc ? t("support.deleteConfirm") : t("performance.delete") }}
                </button>
              </td>
            </tr>
          </tbody>
        </table>
        <p v-if="message" class="px-3 py-2 text-bad">{{ message }}</p>
      </div>
    </template>
  </section>
</template>
