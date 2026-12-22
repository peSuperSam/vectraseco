<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { computed, onMounted, ref, watch } from "vue";
import ReleaseNotes from "../ReleaseNotes.vue";
import { t, translateCode } from "../../i18n";
import { formatBytes } from "../../types";
import { injectLauncher } from "../../composables/useLauncher";
import ConsoleArt from "../ConsoleArt.vue";
import Icon from "../Icon.vue";

const {
  state, config, section, playing, launching, canPlay, newRelease, releases, benches,
  installing, canPrewarm, prewarming, prewarmDone, prewarmTotal,
  choose, pickFolder, play, install, prewarm, stopPrewarm, openPath,
} = injectLauncher();

interface Session {
  started: number;
  seconds: number | null;
  exit_code: number | null;
  safe: boolean;
  estimated: boolean;
  avg_fps?: number | null;
  worst_hitch_ms?: number | null;
  peak_commit_mb?: number | null;
  commit_limit_mb?: number | null;
  cache_warm?: boolean;
  nvidia_heap_low?: boolean;
  build_dev?: boolean;
}
const nvProfileSent = ref(false);
async function fixNvHeap() {
  try {
    await invoke("apply_nv_profile");
    nvProfileSent.value = true;
  } catch (error) {
    console.warn(error);
  }
}
const session = ref<Session | null>(null);
const commitHigh = computed(() => {
  const s = session.value;
  return Boolean(s?.peak_commit_mb && s.commit_limit_mb && s.peak_commit_mb >= s.commit_limit_mb * 0.9);
});
async function playUnified() {
  if (!state.value?.game_ready) {
    await pickFolder();
    return;
  }
  await play();
}
async function loadSession() {
  try {
    session.value = await invoke<Session | null>("last_session");
  } catch (error) {
    // Only the "last session" card goes without.
    console.warn(error);
    session.value = null;
  }
}
onMounted(loadSession);
watch(playing, loadSession);

const failed = computed(() => (session.value?.exit_code ?? 0) !== 0);
const duration = computed(() => {
  const seconds = session.value?.seconds;
  if (seconds == null) return "";
  const minutes = Math.round(seconds / 60);
  const text = minutes < 60 ? `${minutes} min` : `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
  return session.value?.estimated ? `≈ ${text}` : text;
});
const lastBench = computed(() => benches.value[0] ?? null);
const latest = computed(() => newRelease.value ?? releases.value.find((item) => !item.prerelease) ?? null);
const prewarmProgress = computed(() =>
  prewarmTotal.value ? Math.min(100, Math.round((prewarmDone.value / prewarmTotal.value) * 100)) : 0,
);
const prewarmStarted = ref<number | null>(null);
watch(prewarming, (active) => {
  prewarmStarted.value = active ? Date.now() : null;
});
const prewarmMeta = computed(() => {
  if (!prewarming.value || !prewarmStarted.value || prewarmDone.value < 10) return "";
  const elapsed = (Date.now() - prewarmStarted.value) / 1000;
  if (elapsed < 1.0) return "";
  const rate = prewarmDone.value / elapsed;
  if (rate < 0.5) return "";
  const left = Math.max(0, prewarmTotal.value - prewarmDone.value);
  const eta = Math.ceil(left / rate);
  const etaText = eta < 60 ? `~${eta}s` : `~${Math.floor(eta / 60)}m ${String(eta % 60).padStart(2, "0")}s`;
  return `${Math.round(rate)}/s${left > 0 ? ` · ${etaText}` : ""}`;
});

const diagActive = computed(() => Boolean(state.value?.config.dred || state.value?.config.d3d12_debug));
async function disableDiagnostics() {
  if (state.value?.config.dred) await choose("dred", false);
  if (state.value?.config.d3d12_debug) await choose("d3d12_debug", false);
}

const profiles = [
  { id: "SeriesX", model: "x", name: "play.seriesX", feature: "play.featureX", memory: "play.memX", help: "help.seriesX" },
  { id: "SeriesS", model: "s", name: "play.seriesS", feature: "play.featureS", memory: "play.memS", help: "help.seriesS" },
] as const;

const hwItems = computed(() => {
  if (!state.value) return [];
  const { host, cache_bytes } = state.value;
  return [
    { label: "GPU", value: host.gpu || "—" },
    { label: t("system.vram"), value: host.vram_gb ? `${host.vram_gb} GB` : "—" },
    { label: t("system.ram"), value: host.ram_gb ? `${host.ram_gb} GB` : "—" },
    { label: t("system.cache"), value: formatBytes(cache_bytes) },
  ];
});
const lowVramSeriesX = computed(() =>
  Boolean(
    state.value &&
    state.value.host.vram_gb &&
    state.value.host.vram_gb <= 8 &&
    config.value?.profile === "SeriesX" &&
    !playing.value,
  ),
);
</script>

<template>
  <section v-if="state" class="flex flex-col gap-4">
    <div v-if="lowVramSeriesX" class="flex items-center gap-3 rounded-xl border border-warn/40 bg-warn/10 px-4 py-2.5">
      <Icon name="alert" :size="16" class="shrink-0 text-warn" />
      <p class="min-w-0 flex-1 text-[12.5px] text-ivory">{{ t("home.lowVramSeriesX", { vram: String(state.host.vram_gb) }) }}</p>
      <button class="oly-btn !py-1 !text-[11.5px]" @click="choose('profile', 'SeriesS')">
        {{ t("home.switchSeriesS") }}
      </button>
    </div>

    <div v-if="session?.nvidia_heap_low && !nvProfileSent && !playing" class="flex items-center gap-3 rounded-xl border border-warn/40 bg-warn/10 px-4 py-2.5">
      <Icon name="alert" :size="16" class="shrink-0 text-warn" />
      <p class="min-w-0 flex-1 text-[12.5px] text-ivory">{{ t("home.nvHeapLow") }}</p>
      <button class="oly-btn !py-1 !text-[11.5px]" @click="fixNvHeap">
        {{ t("home.fixNvHeap") }}
      </button>
    </div>

    <div v-if="diagActive" class="flex items-center gap-3 rounded-xl border border-warn/40 bg-warn/10 px-4 py-2.5">
      <Icon name="alert" :size="16" class="shrink-0 text-warn" />
      <p class="min-w-0 flex-1 text-[12.5px] text-ivory">{{ t("home.diagActive") }}</p>
      <button class="oly-btn !py-1 !text-[11.5px]" :disabled="playing" @click="disableDiagnostics">
        {{ t("home.disableDiag") }}
      </button>
    </div>

    <div v-if="newRelease" class="flex items-center gap-3 rounded-xl border border-gold/50 bg-gold/10 px-4 py-3">
      <Icon name="bolt" :size="18" class="shrink-0 text-gold" />
      <p class="min-w-0 flex-1 text-[13px] font-medium text-ivory">{{ t("home.newVersion", { tag: newRelease.tag }) }}</p>
      <button class="oly-btn" @click="section = 'versions'">{{ t("home.seeNotes") }}</button>
      <button class="oly-btn !border-gold/50 !text-gold-soft hover:!bg-gold/15" :disabled="installing || playing" @click="install(newRelease.tag)">
        {{ t("versions.install") }}
      </button>
    </div>

    <div class="oly-hero flex flex-col gap-5 p-6 sm:flex-row sm:items-center">
      <div class="min-w-0 flex-1">
        <div v-if="session && !playing" class="flex flex-wrap items-center gap-2">
          <span
            class="inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[11px] font-medium"
            :class="
              session.cache_warm
                ? 'border-ok/30 bg-ok/10 text-ok'
                : 'border-warn/30 bg-warn/10 text-warn'
            "
          >
            <span class="size-1.5 rounded-full" :class="session.cache_warm ? 'bg-ok' : 'bg-warn'" />
            {{ session.cache_warm ? t("home.cacheWarm") : t("home.cacheCold") }}
          </span>
          <span
            v-if="session.build_dev"
            class="inline-flex items-center gap-1.5 rounded-full border border-warn/35 bg-warn/10 px-2.5 py-0.5 text-[11px] font-medium text-warn"
            :title="t('home.devBuildHint')"
          >
            {{ t("home.devBuild") }}
          </span>
        </div>

        <h1 class="font-display mt-2 truncate text-[38px] font-extrabold uppercase leading-[0.95] tracking-[0.015em] text-ivory">
          {{ state.game_ready ? "VectraSeco" : t("play.noFolder") }}
        </h1>

        <p v-if="state.on_onedrive" class="mt-2 text-[11px] leading-4 text-warn">{{ t("play.onedrive") }}</p>

        <div v-if="!state.game_ready" class="mt-4 flex flex-wrap items-center gap-2">
          <button class="oly-btn" @click="pickFolder">
            <Icon name="folder" :size="14" />
            {{ t("play.changeFolder") }}
          </button>
        </div>

        <div v-if="prewarming" class="mt-3 max-w-sm">
          <div v-if="prewarmTotal > 0" class="oly-progress h-1">
            <div class="oly-progress-fill" :style="{ width: `${prewarmProgress}%` }" />
          </div>
          <div class="mt-1.5 flex items-center justify-between gap-2 text-[11px] tabular-nums text-secondary">
            <span v-if="prewarmTotal > 0">{{ t("system.prewarmProgress", { done: String(prewarmDone), total: String(prewarmTotal) }) }}</span>
            <span v-else>{{ t("system.prewarming") }}</span>
            <div class="flex items-center gap-2">
              <span v-if="prewarmMeta" class="text-muted">{{ prewarmMeta }}</span>
              <button class="inline-flex items-center gap-1 rounded-md border border-line bg-elevated px-2 py-0.5 text-[11px] text-secondary transition hover:border-bad/60 hover:text-ivory" @click="stopPrewarm">
                <Icon name="close" :size="11" />
                {{ t("system.prewarmStop") }}
              </button>
            </div>
          </div>
        </div>
      </div>

      <div class="flex shrink-0 flex-col items-center gap-2">
        <button
          class="oly-btn-play flex h-[62px] w-56 items-center justify-center gap-3 rounded-xl text-[22px] uppercase"
          :class="{ 'is-running': playing }"
          :disabled="!canPlay && state.game_ready && !prewarming"
          @click="playUnified"
        >
          <Icon :name="prewarming ? 'bolt' : 'play'" :size="19" :class="prewarming ? 'animate-pulse' : ''" />
          {{
            prewarming
              ? t("system.prewarming")
              : playing
                ? t("footer.playing")
                : launching
                  ? t("home.launching")
                  : t("footer.play")
          }}
        </button>
        <p v-if="state.play_block_reason" class="max-w-56 text-center text-[11px] leading-4 text-warn">
          {{ translateCode(state.play_block_reason) }}
        </p>
      </div>
    </div>

    <div
      v-if="(session && !playing) || lastBench"
      class="grid gap-3"
      :class="session && !playing && lastBench ? 'grid-cols-2' : 'grid-cols-1'"
    >
      <div v-if="session && !playing" class="oly-stat-card flex items-center justify-between gap-3 px-4 py-3">
        <div class="min-w-0">
          <p class="text-[11px] font-medium text-muted">{{ t("home.lastSession") }}</p>
          <p class="mt-0.5 truncate text-[12.5px] font-medium tabular-nums text-ivory">
            {{ new Date(session.started * 1000).toLocaleString() }}
            <span v-if="duration" class="text-secondary"> · {{ duration }}</span>
            <span v-if="session.safe" class="text-warn"> · {{ t("home.safeTag") }}</span>
          </p>
          <p v-if="session.avg_fps || session.worst_hitch_ms || session.peak_commit_mb" class="mt-0.5 truncate text-[11px] tabular-nums text-secondary">
            <span v-if="session.avg_fps">{{ session.avg_fps.toFixed(1) }} FPS</span>
            <span v-if="session.worst_hitch_ms"> · {{ t("home.worstHitch", { ms: String(Math.round(session.worst_hitch_ms)) }) }}</span>
            <span v-if="session.peak_commit_mb" :class="commitHigh ? 'text-warn font-medium' : ''">
              · {{ (session.peak_commit_mb / 1024).toFixed(1) }} GB{{ session.commit_limit_mb ? ` / ${(session.commit_limit_mb / 1024).toFixed(0)} GB` : "" }}
            </span>
          </p>
        </div>
        <div class="flex shrink-0 items-center gap-2">
          <span
            v-if="session.exit_code != null"
            class="rounded-full border px-2.5 py-0.5 text-[11px] font-medium"
            :class="failed ? 'border-bad/30 bg-bad/10 text-bad' : 'border-ok/30 bg-ok/10 text-ok'"
          >
            {{ failed ? t("home.closedBadly") : t("home.closedWell") }}
          </span>
          <button
            class="oly-btn !px-2.5 !py-1 !text-[11px]"
            :title="t('footer.viewLogs')"
            @click="openPath('log')"
          >
            <Icon name="file" :size="13" />
          </button>
          <button
            v-if="failed"
            class="oly-btn !py-1 !text-[11px]"
            :disabled="!canPlay"
            :title="t('home.safeHelp')"
            @click="play(true)"
          >
            {{ t("home.safePlay") }}
          </button>
        </div>
      </div>

      <button
        v-if="lastBench"
        class="oly-stat-card group flex items-center justify-between gap-3 px-4 py-3 text-left hover:border-gold/45"
        @click="section = 'performance'"
      >
        <div class="min-w-0">
          <p class="text-[11px] font-medium text-muted group-hover:text-secondary">{{ t("nav.performance") }}</p>
          <p class="mt-0.5 truncate text-[12.5px] font-semibold tabular-nums text-ivory">
            {{ lastBench.average_fps.toFixed(1) }} FPS
            <span class="font-normal text-secondary"> · 1% low {{ lastBench.low_1_fps.toFixed(1) }}</span>
          </p>
        </div>
        <Icon name="chart" :size="16" class="shrink-0 text-muted group-hover:text-gold" />
      </button>
    </div>

    <div class="flex flex-col gap-2">
      <h2 class="px-0.5 text-[12px] font-semibold text-secondary">{{ t("play.console") }}</h2>
      <div class="grid grid-cols-2 gap-4">
        <button
          v-for="profile in profiles"
          :key="profile.id"
          class="group oly-card relative flex items-center gap-4 px-4 py-4 text-left"
          :class="config?.profile === profile.id ? 'oly-card-active !border-gold/80' : 'hover:!border-gold/35'"
          :title="t(profile.help)"
          :aria-pressed="config?.profile === profile.id"
          @click="choose('profile', profile.id)"
        >
          <span
            v-if="config?.profile === profile.id"
            class="absolute right-3 top-3 grid size-5 place-items-center rounded-full bg-gold text-navy"
            aria-hidden="true"
          >
            <Icon name="check" :size="12" />
          </span>
          <ConsoleArt :model="profile.model" :active="config?.profile === profile.id" />
          <span class="flex min-w-0 flex-col gap-1 pr-6">
            <span class="font-display text-[24px] font-bold uppercase leading-none tracking-[0.02em] text-ivory">
              {{ t(profile.name) }}
            </span>
            <span class="mt-1 text-[12.5px] leading-4 text-secondary">{{ t(profile.feature) }}</span>
            <span class="text-[11px] tabular-nums text-muted">{{ t(profile.memory) }}</span>
          </span>
        </button>
      </div>
    </div>

    <div class="oly-stat-card grid grid-cols-[1.8fr_repeat(3,1fr)] divide-x divide-line/80 py-3">
      <div v-for="item in hwItems" :key="item.label" class="min-w-0 px-4">
        <p class="text-[10.5px] font-medium text-muted">{{ item.label }}</p>
        <p class="mt-0.5 truncate text-[12.5px] font-semibold tabular-nums text-ivory" :title="item.value">
          {{ item.value }}
        </p>
      </div>
    </div>

    <div v-if="latest?.notes" class="oly-card p-4">
      <div class="flex items-center gap-3">
        <p class="flex-1 text-[13px] font-semibold text-ivory">{{ t("home.news", { tag: latest.tag }) }}</p>
        <button class="oly-btn" @click="section = 'versions'">{{ t("home.seeNotes") }}</button>
      </div>
      <ReleaseNotes class="mt-2 max-h-32 overflow-y-auto" :text="latest.notes" />
    </div>
  </section>
</template>
