<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { computed, onMounted, ref, watch } from "vue";
import ReleaseNotes from "../ReleaseNotes.vue";
import { locale, t, translateCode } from "../../i18n";
import { injectLauncher } from "../../composables/useLauncher";
import ConsoleArt from "../ConsoleArt.vue";
import Icon from "../Icon.vue";
import SunsetScene from "../SunsetScene.vue";
import { background } from "../../composables/useBackground";

const {
  state, config, section, playing, launching, canPlay, newRelease, releases, benches,
  installing, prewarming, prewarmDone, prewarmTotal, firstOpen,
  choose, pickFolder, play, install, stopPrewarm, openPath,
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

const title = computed(() => {
  if (!state.value?.game_ready) return t("home.noFolder");
  if (prewarming.value) return t("home.preparing");
  if (playing.value) return t("home.playing");
  return state.value.play_block_reason ? t("home.blocked") : t("home.ready");
});
const summary = computed(() => {
  const current = config.value;
  if (!current) return "";
  return [
    t(current.profile === "SeriesX" ? "play.seriesX" : "play.seriesS"),
    t(current.display_mode === "Borderless" ? "home.borderless" : "home.windowed"),
    current.fps_cap === "Unset" ? t("home.fpsUnlocked") : t("home.fpsCap", { fps: current.fps_cap.slice(3) }),
  ].join(", ");
});
/** The next opening has shaders and pipelines to make, which can look like a freeze. */
const slowOpen = computed(() => firstOpen.value || session.value?.cache_warm === false);
const lowVramSeriesX = computed(() =>
  Boolean(
    state.value &&
    state.value.host.vram_gb &&
    state.value.host.vram_gb <= 8 &&
    config.value?.profile === "SeriesX" &&
    !playing.value,
  ),
);

const sessionDate = computed(() => {
  if (!session.value) return "";
  const date = new Date(session.value.started * 1000).toLocaleString(locale.value, { dateStyle: "short", timeStyle: "short" });
  return [date, duration.value].filter(Boolean).join(" · ");
});
const stats = computed(() => {
  const s = session.value;
  if (!s) return [];
  const rows: { label: string; value: string; tone: string }[] = [];
  const add = (label: string, value: string, tone = "text-ivory") => rows.push({ label: t(label), value, tone });
  if (s.avg_fps) add("home.statAverage", `${s.avg_fps.toFixed(1)} FPS`);
  if (s.worst_hitch_ms) add("home.statHitch", `${Math.round(s.worst_hitch_ms)} ms`);
  if (s.peak_commit_mb) {
    const limit = s.commit_limit_mb ? ` / ${(s.commit_limit_mb / 1024).toFixed(0)}` : "";
    add("home.statMemory", `${(s.peak_commit_mb / 1024).toFixed(1)}${limit} GB`, commitHigh.value ? "text-warn" : "text-ivory");
  }
  if (s.exit_code != null) {
    add("home.statEnd", t(failed.value ? "home.closedBadly" : "home.closedWell"), failed.value ? "text-bad" : "text-ok");
  }
  return rows;
});

const warnings = computed(() => {
  const current = state.value;
  if (!current) return [];
  return [
    {
      id: "vram", on: lowVramSeriesX.value, text: t("home.lowVramSeriesX", { vram: String(current.host.vram_gb) }),
      action: t("home.switchSeriesS"), disabled: false, run: () => choose("profile", "SeriesS"),
    },
    {
      id: "heap", on: Boolean(session.value?.nvidia_heap_low) && !nvProfileSent.value && !playing.value,
      text: t("home.nvHeapLow"), action: t("home.fixNvHeap"), disabled: false, run: fixNvHeap,
    },
    {
      id: "diagnostics", on: diagActive.value, text: t("home.diagActive"),
      action: t("home.disableDiag"), disabled: playing.value, run: disableDiagnostics,
    },
  ].filter((item) => item.on);
});
</script>

<template>
  <section v-if="state">
    <div class="flex min-h-[calc(100vh-92px)] flex-col">
      <div class="relative isolate flex min-h-[292px] flex-1 flex-col justify-center overflow-hidden px-8 py-4">
        <SunsetScene v-if="!background" class="-z-10" />
        <span
          v-if="session?.build_dev && !playing"
          class="mb-2 self-start bg-warn px-2 py-0.5 text-[12px] font-semibold text-navy"
          :title="t('home.devBuildHint')"
        >
          {{ t("home.devBuild") }}
        </span>
        <h1 class="font-display max-w-[440px] text-[64px] leading-[1.08] text-ivory">{{ title }}</h1>
        <p class="mt-2.5 max-w-[420px] text-[15px] font-medium leading-6 text-ivory">{{ summary }}</p>
        <p v-if="state.on_onedrive" class="mt-2 max-w-[420px] text-[13px] leading-5 text-warn">{{ t("play.onedrive") }}</p>

        <button
          class="oly-btn-play mt-5 flex h-[68px] w-[264px] shrink-0 items-center justify-center gap-3 text-[30px]"
          :disabled="!canPlay && state.game_ready"
          @click="playUnified"
        >
          <Icon :name="!state.game_ready ? 'folder' : prewarming ? 'bolt' : 'play'" :size="24" />
          {{
            !state.game_ready
              ? t("home.pickFolder")
              : prewarming
                ? t("home.wait")
                : playing
                  ? t("footer.playing")
                  : launching
                    ? t("home.launching")
                    : t("footer.play")
          }}
        </button>
        <p v-if="state.play_block_reason" class="mt-2 max-w-[420px] text-[13px] leading-5 text-warn">
          {{ translateCode(state.play_block_reason) }}
        </p>

        <div v-if="prewarming" class="mt-4 w-[400px]">
          <div v-if="prewarmTotal > 0" class="oly-progress h-1.5">
            <div class="oly-progress-fill" :style="{ width: `${prewarmProgress}%` }" />
          </div>
          <div class="mt-2 flex items-center gap-3 text-[13px] tabular-nums text-ivory">
            <span v-if="prewarmTotal > 0">{{ t("system.prewarmProgress", { done: String(prewarmDone), total: String(prewarmTotal) }) }}</span>
            <span v-else>{{ t("system.prewarming") }}</span>
            <span v-if="prewarmMeta" class="text-secondary">{{ prewarmMeta }}</span>
            <button class="oly-btn ml-auto" @click="stopPrewarm">
              <Icon name="close" :size="12" />
              {{ t("system.prewarmStop") }}
            </button>
          </div>
        </div>
      </div>

      <div v-if="slowOpen && state.game_ready" class="flex items-center gap-3.5 bg-notice px-8 py-2.5 text-navy" role="status">
        <Icon name="clock" :size="26" />
        <p class="min-w-0 text-[14px] font-medium leading-5">
          <strong class="block font-bold">{{ t(firstOpen ? "home.firstOpen" : "home.coldOpen") }}</strong>
          {{ t("home.slowOpen") }}
        </p>
      </div>

      <div v-if="newRelease" class="flex items-center gap-3 bg-gold-soft px-8 py-2.5 text-navy">
        <Icon name="bolt" :size="20" />
        <p class="min-w-0 flex-1 text-[14px] font-bold">{{ t("home.newVersion", { tag: newRelease.tag }) }}</p>
        <button class="oly-btn" @click="section = 'versions'">{{ t("home.seeNotes") }}</button>
        <button class="oly-btn" :disabled="installing || playing" @click="install(newRelease.tag)">{{ t("versions.install") }}</button>
      </div>

      <div v-for="item in warnings" :key="item.id" class="flex items-center gap-3 border-b border-line bg-elevated px-8 py-2">
        <Icon name="alert" :size="18" class="text-warn" />
        <p class="min-w-0 flex-1 text-[13px] leading-5 text-ivory">{{ item.text }}</p>
        <button class="oly-btn" :disabled="item.disabled" @click="item.run">{{ item.action }}</button>
      </div>

      <div class="grid grid-cols-[1fr_1fr_1.1fr] gap-3.5 px-8 py-5" :class="background ? '' : 'bg-navy'">
        <button
          v-for="profile in profiles"
          :key="profile.id"
          class="flex min-h-[148px] items-center gap-4 px-4 py-3 text-left"
          :class="config?.profile === profile.id ? 'bg-gold text-navy' : 'bg-elevated text-ivory hover:bg-[#40206a]'"
          :title="t(profile.help)"
          :aria-pressed="config?.profile === profile.id"
          @click="choose('profile', profile.id)"
        >
          <ConsoleArt :model="profile.model" :active="config?.profile === profile.id" />
          <span class="flex min-w-0 flex-col gap-1">
            <span class="font-display text-[28px] leading-tight">{{ t(profile.name) }}</span>
            <span class="text-[13px] font-semibold leading-[1.35]" :class="config?.profile === profile.id ? '' : 'text-secondary'">
              {{ t(profile.feature) }}<br />{{ t(profile.memory) }}
            </span>
            <span v-if="config?.profile === profile.id" class="flex items-center gap-1 text-[13px] font-bold">
              <Icon name="check" :size="15" />{{ t("home.inUse") }}
            </span>
          </span>
        </button>

        <div class="flex min-w-0 flex-col justify-center gap-0.5 pl-3 text-[13px] leading-5 text-secondary">
          <div class="flex items-baseline justify-between gap-3">
            <h2 class="font-display truncate text-[21px] leading-tight text-ivory">{{ t("home.lastSession") }}</h2>
            <button class="shrink-0 font-semibold text-gold-soft hover:text-ivory" @click="openPath('log')">{{ t("footer.viewLogs") }}</button>
          </div>
          <template v-if="session && !playing">
            <p class="truncate tabular-nums">
              {{ sessionDate }}<span v-if="session.safe" class="text-warn"> · {{ t("home.safeTag") }}</span>
            </p>
            <p v-for="row in stats" :key="row.label" class="flex justify-between gap-3">
              <span class="truncate">{{ row.label }}</span>
              <span class="whitespace-nowrap font-bold tabular-nums" :class="row.tone">{{ row.value }}</span>
            </p>
          </template>
          <p v-else>{{ playing ? t("footer.running") : t("home.noSession") }}</p>
          <button v-if="lastBench" class="flex justify-between gap-3 text-left hover:text-ivory" @click="section = 'performance'">
            <span class="truncate underline decoration-muted underline-offset-4">{{ t("home.statBench") }}</span>
            <span class="whitespace-nowrap font-bold tabular-nums text-ivory">{{ lastBench.average_fps.toFixed(1) }} FPS</span>
          </button>
          <button
            v-if="session && failed && !playing"
            class="oly-btn mt-1.5 self-start"
            :disabled="!canPlay"
            :title="t('home.safeHelp')"
            @click="play(true)"
          >
            {{ t("home.safePlay") }}
          </button>
        </div>
      </div>
    </div>

    <div v-if="latest?.notes" class="px-8 py-6" :class="background ? '' : 'bg-surface'">
      <div class="flex items-center gap-3">
        <h2 class="font-display flex-1 text-[21px] text-ivory">{{ t("home.news", { tag: latest.tag }) }}</h2>
        <button class="oly-btn" @click="section = 'versions'">{{ t("home.seeNotes") }}</button>
      </div>
      <ReleaseNotes class="mt-2 max-h-40 max-w-[75ch] overflow-y-auto" :text="latest.notes" />
    </div>
  </section>
</template>
