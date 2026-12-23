<script setup lang="ts">
import { computed, ref, watch } from "vue";
import ReleaseNotes from "../ReleaseNotes.vue";
import { locale, t, translateCode } from "../../i18n";
import { injectLauncher } from "../../composables/useLauncher";
import ConsoleArt from "../ConsoleArt.vue";
import GaragePopover from "../GaragePopover.vue";
import HomeNews from "../HomeNews.vue";
import Icon from "../Icon.vue";
import QuickSettings from "../QuickSettings.vue";
import SunsetScene from "../SunsetScene.vue";
import UpdateProgress from "../UpdateProgress.vue";
import { background } from "../../composables/useBackground";

const {
  state, config, section, playing, launching, canPlay, newRelease, releases, benches, session, news, justPlayed,
  prewarming, prewarmDone, prewarmTotal, choose, pickFolder, play, stopPrewarm, openPath,
} = injectLauncher();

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
</script>

<template>
  <section v-if="state">
    <div class="flex min-h-[calc(100vh-92px)] flex-col">
      <UpdateProgress class="shrink-0 !px-8" />
      <div class="relative isolate flex min-h-[292px] flex-1 flex-col justify-center overflow-hidden px-8 py-4">
        <SunsetScene v-if="!background" class="-z-10" />
        <GaragePopover v-if="!background" class="absolute right-6 top-4 z-10" />
        <span
          v-if="session?.build_dev && !playing"
          class="mb-2 self-start bg-warn px-2 py-0.5 text-[13px] font-semibold text-navy"
          :title="t('home.devBuildHint')"
        >
          {{ t("home.devBuild") }}
        </span>
        <h1 class="font-display max-w-[440px] text-[64px] leading-[1.08] text-ivory">{{ title }}</h1>
        <button
          data-first
          class="oly-btn-play mt-4 flex h-[68px] w-[264px] shrink-0 items-center justify-center gap-3 text-[30px]"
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

        <QuickSettings v-else-if="state.game_ready && !prewarming" class="mt-4 self-start" />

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

        <div v-if="justPlayed && session" class="flex min-w-0 flex-col justify-center bg-elevated px-4 py-3 text-[13px] leading-5 text-secondary">
          <div class="flex items-start justify-between gap-2">
            <h2 class="font-display text-[21px] leading-tight text-ivory">{{ t("home.played", { time: duration }) }}</h2>
            <button class="shrink-0 p-1 hover:text-ivory" :aria-label="t('header.close')" @click="justPlayed = false"><Icon name="close" :size="14" /></button>
          </div>
          <p v-if="session.avg_fps" class="mt-1 text-ivory">
            <span class="font-display text-[34px] leading-tight text-gold-soft">{{ Math.round(session.avg_fps) }}</span><span class="ml-1.5">{{ t("home.playedFps") }}</span>
          </p>
          <p class="mt-1">{{ t(commitHigh ? "home.playedMemory" : "home.playedWell") }}</p>
        </div>
        <HomeNews v-else-if="news && !(session && failed)" />
        <div v-else class="flex min-w-0 flex-col justify-center gap-0.5 pl-3 text-[13px] leading-5 text-secondary">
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
            @click="play({ safe: true })"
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
