<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { computed, ref } from "vue";
import { t, translateCode } from "../../i18n";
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
// Newest first: B is the latest run and A the one before it.
const b = computed(() => benches.value.find((row) => row.time_utc === pickedB.value) ?? benches.value[0]);
const a = computed(() => benches.value.find((row) => row.time_utc === pickedA.value) ?? benches.value[1] ?? b.value);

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
      <h1 class="font-display text-[28px] font-bold uppercase leading-none tracking-[0.02em] text-ivory">{{ t("nav.performance") }}</h1>
      <p class="mt-1 text-[12.5px] text-secondary">{{ t("performance.lead") }}</p>
    </div>
    <p v-if="!benches.length" class="oly-card px-4 py-8 text-center text-[13px] text-secondary">{{ t("bench.empty") }}</p>
    <template v-else>
      <div class="grid grid-cols-4 gap-3">
        <div v-for="metric in metrics" :key="metric.key" class="oly-stat-card px-3.5 py-3 tabular-nums">
          <p class="text-[11px] font-medium text-muted">{{ t(metric.label) }}</p>
          <p class="font-display mt-1 text-[28px] font-bold leading-none text-ivory">{{ b?.[metric.key].toFixed(1) }}</p>
          <p class="mt-1 text-[11px]" :class="delta(metric.key, metric.lower).tone">{{ delta(metric.key, metric.lower).text }}</p>
        </div>
      </div>

      <div v-if="a?.curve.length || b?.curve.length" class="oly-card p-4">
        <p class="text-[12px] text-secondary">
          {{ t("performance.curve") }} · <span>A ┄</span> <span class="text-gold">B ─</span>
        </p>
        <svg viewBox="0 0 600 140" preserveAspectRatio="none" class="mt-2 h-36 w-full" role="img" :aria-label="t('performance.curve')">
          <line v-for="n in 3" :key="n" x1="0" x2="600" :y1="n * 35" :y2="n * 35" stroke="#23293a" />
          <polyline :points="points(a)" fill="none" stroke="#9ca5ba" stroke-width="1" stroke-dasharray="3 3" vector-effect="non-scaling-stroke" />
          <polyline :points="points(b)" fill="none" stroke="#f5a623" stroke-width="1.5" vector-effect="non-scaling-stroke" />
        </svg>
      </div>

      <div class="oly-card p-4 text-[12px]">
        <h2 class="font-semibold text-ivory">{{ t("performance.diff") }}</h2>
        <p v-if="changes === null" class="mt-1 text-muted">{{ t("performance.noSettings") }}</p>
        <p v-else-if="!changes.length" class="mt-1 text-muted">{{ t("performance.same") }}</p>
        <p v-for="change in changes ?? []" :key="change.key" class="mt-1 text-secondary">
          {{ change.key }}: {{ change.from }} → <span class="text-gold">{{ change.to }}</span>
        </p>
      </div>

      <div class="oly-card overflow-x-auto">
        <table class="w-full border-collapse text-left text-[12px] tabular-nums">
          <thead>
            <tr class="border-b border-line text-[11px] uppercase tracking-wider text-muted">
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
            <tr v-for="row in benches" :key="row.time_utc" class="border-t border-line hover:bg-elevated/40">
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
                <span class="block text-[10px] text-muted">{{ tags(row) }}</span>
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
