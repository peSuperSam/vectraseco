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
  choose, pickFolder, play, install, prewarm,
} = injectLauncher();

interface Session {
  started: number;
  seconds: number | null;
  exit_code: number | null;
  safe: boolean;
  estimated: boolean;
}
const session = ref<Session | null>(null);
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
</script>

<template>
  <section v-if="state" class="flex flex-col gap-4">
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
        <div class="flex flex-wrap items-center gap-2">
          <span
            class="inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[11px] font-medium"
            :class="
              state.game_ready
                ? 'border-ok/30 bg-ok/10 text-ok'
                : 'border-bad/30 bg-bad/10 text-bad'
            "
          >
            <span class="size-1.5 rounded-full" :class="state.game_ready ? 'bg-ok' : 'bg-bad'" />
            {{ state.game_ready ? t("play.exeFound") : t("play.exeMissing") }}
          </span>
        </div>

        <h1
          class="font-display mt-2.5 truncate text-[38px] font-extrabold uppercase leading-[0.95] tracking-[0.015em] text-ivory"
          :title="state.game_dir ?? ''"
        >
          {{ state.game_name ?? t("play.noFolder") }}
        </h1>

        <p v-if="state.on_onedrive" class="mt-2 text-[11px] leading-4 text-warn">{{ t("play.onedrive") }}</p>

        <div class="mt-4 flex flex-wrap items-center gap-2">
          <button class="oly-btn" @click="pickFolder">
            <Icon name="folder" :size="14" />
            {{ t("play.changeFolder") }}
          </button>
          <button
            class="oly-btn"
            :disabled="!canPrewarm && !prewarming"
            :title="t('help.prewarm')"
            @click="prewarm"
          >
            <Icon name="bolt" :size="14" :class="prewarming ? 'text-gold animate-pulse' : ''" />
            {{ prewarming ? t("system.prewarming") : t("system.prewarm") }}
          </button>
        </div>

        <div v-if="prewarming && prewarmTotal > 0" class="mt-3 max-w-sm">
          <div class="oly-progress h-1">
            <div class="oly-progress-fill" :style="{ width: `${prewarmProgress}%` }" />
          </div>
          <p class="mt-1 text-[11px] tabular-nums text-secondary">
            {{ t("system.prewarmProgress", { done: String(prewarmDone), total: String(prewarmTotal) }) }}
          </p>
        </div>
      </div>

      <div class="flex shrink-0 flex-col items-center gap-2">
        <button
          class="oly-btn-play flex h-[62px] w-56 items-center justify-center gap-3 rounded-xl text-[22px] uppercase"
          :class="{ 'is-running': playing }"
          :disabled="!canPlay"
          @click="play()"
        >
          <Icon name="play" :size="19" />
          {{ playing ? t("footer.playing") : launching ? t("home.launching") : t("footer.play") }}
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
