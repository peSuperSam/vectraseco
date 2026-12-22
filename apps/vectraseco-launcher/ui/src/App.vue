<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import { background, loadBackground } from "./composables/useBackground";
import { startGamepad } from "./composables/useGamepad";
import { provide } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import CacheConfirmModal from "./components/CacheConfirmModal.vue";
import Icon, { type IconName } from "./components/Icon.vue";
import AppLogo from "./components/AppLogo.vue";
import Onboarding from "./components/Onboarding.vue";
import SplashScreen from "./components/SplashScreen.vue";
import Wordmark from "./components/Wordmark.vue";
import HomeSection from "./components/sections/HomeSection.vue";
import PerformanceSection from "./components/sections/PerformanceSection.vue";
import SettingsSection from "./components/sections/SettingsSection.vue";
import SupportSection from "./components/sections/SupportSection.vue";
import VersionsSection from "./components/sections/VersionsSection.vue";
import { launcherKey, useLauncher } from "./composables/useLauncher";
import { t, translateCode } from "./i18n";
import { exitCodeHex, type Section } from "./types";

const launcher = useLauncher();
provide(launcherKey, launcher);
const {
  state, splash, playing, prewarming, confirmCache, busy, tour, section, crash, updateCode, updateLabel,
  splashLines, sections, statusText, crashHint, afterSplash, finishTour, clearCache, openPath,
  zipLogs, openLink, play, canPlay, newRelease, startError, start,
} = launcher;

const toastVisible = ref(false);
const toastText = ref("");
const crashCopied = ref(false);
let toastTimer: number | null = null;
watch(statusText, (msg) => {
  if (!msg) return;
  toastText.value = msg;
  toastVisible.value = true;
  if (toastTimer != null) window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => { toastVisible.value = false; }, 5000);
});
function hideToast() {
  toastVisible.value = false;
  if (toastTimer != null) {
    window.clearTimeout(toastTimer);
    toastTimer = null;
  }
}
async function copyCrashSummary() {
  if (!crash.value) return;
  const text = [
    `VectraSeco v${state.value?.version ?? "?"}`,
    `Exit code: ${crash.value.exit_code} (${exitCodeHex(crash.value.exit_code)})`,
    state.value?.host.gpu ? `GPU: ${state.value.host.gpu}` : "",
    crashHint.value ? `Hint: ${crashHint.value}` : "",
  ].filter(Boolean).join("\n");
  try {
    await navigator.clipboard.writeText(text);
    crashCopied.value = true;
    window.setTimeout(() => { crashCopied.value = false; }, 2000);
  } catch (error) {
    console.warn(error);
  }
}

onMounted(loadBackground);
// `openPath` waits for the state, which is what failed here.
function openFromSplash(target: "folder" | "log") {
  invoke("open_paths", { target }).catch((error) => {
    startError.value = translateCode(String(error));
  });
}
let stopGamepad = () => {};
function onKeydown(event: KeyboardEvent) {
  if (playing.value) return;
  const target = event.target as HTMLElement | null;
  if (target && ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName)) return;
  if (event.ctrlKey && event.key === "Enter" && canPlay.value) {
    event.preventDefault();
    void play(false);
    return;
  }
  if (!event.ctrlKey && !event.altKey && !event.metaKey) {
    const idx = Number(event.key) - 1;
    if (event.key >= "1" && event.key <= "5" && idx < sections.value.length) {
      section.value = sections.value[idx].id;
    }
  }
}
onMounted(() => {
  window.addEventListener("keydown", onKeydown);
  stopGamepad = startGamepad({
    active: () => !playing.value,
    section: (step) => {
      const ids = sections.value.map((item) => item.id);
      section.value = ids[(ids.indexOf(section.value) + step + ids.length) % ids.length];
    },
  });
});
onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKeydown);
  stopGamepad();
});

const pages = {
  home: HomeSection,
  settings: SettingsSection,
  versions: VersionsSection,
  performance: PerformanceSection,
  support: SupportSection,
};
const navIcons: Record<Section, IconName> = {
  home: "play",
  settings: "settings",
  versions: "archive",
  performance: "chart",
  support: "system",
};

const windowButton =
  "grid size-8 place-items-center rounded-md text-secondary hover:bg-elevated hover:text-ivory";
const closeButton =
  "grid size-8 place-items-center rounded-md text-secondary hover:bg-bad/90 hover:text-white";
const linkButton =
  "flex items-center gap-2.5 rounded-lg px-3 py-1.5 text-left text-[12px] font-medium text-muted hover:bg-elevated/80 hover:text-ivory disabled:text-muted/50";
</script>

<template>
  <div class="relative flex h-full flex-col bg-navy text-ivory">
    <template v-if="state">
      <header data-tauri-drag-region class="flex h-12 shrink-0 items-center gap-3 border-b border-line/80 bg-panel/95 px-3.5">
        <AppLogo :size="22" />
        <Wordmark />
        <button
          class="rounded-full border px-2.5 py-0.5 text-[11px] font-medium tabular-nums"
          :class="updateCode === 'tag' || updateCode === 'restart' ? 'border-gold/70 bg-gold/12 text-gold-soft' : 'border-line bg-surface/80 text-muted hover:border-line hover:text-secondary'"
          :title="updateLabel"
          @click="section = 'versions'"
        >
          v{{ state.version }}<template v-if="updateCode === 'tag' || updateCode === 'restart'"> · {{ updateLabel }}</template>
        </button>
        <span class="ml-auto flex items-center gap-1">
          <button :class="windowButton" :title="t('header.minimize')" @click="getCurrentWindow().minimize()">
            <Icon name="minimize" :size="14" />
          </button>
          <button :class="windowButton" :title="t('header.maximize')" @click="getCurrentWindow().toggleMaximize()">
            <Icon name="maximize" :size="13" />
          </button>
          <button :class="closeButton" :title="t('header.close')" @click="getCurrentWindow().close()">
            <Icon name="close" :size="14" />
          </button>
        </span>
      </header>

      <div class="grid min-h-0 flex-1 grid-cols-[204px_1fr]">
        <aside class="flex min-h-0 flex-col gap-1 border-r border-line/80 bg-panel px-2.5 py-3.5">
          <nav class="flex flex-col gap-1">
            <button
              v-for="item in sections"
              :key="item.id"
              class="relative flex items-center gap-2.5 rounded-lg border px-3 py-2.5 text-left text-[13px] font-medium"
              :class="
                section === item.id
                  ? 'oly-nav-active border-gold/35 text-ivory'
                  : 'border-transparent text-secondary hover:bg-elevated/70 hover:text-ivory'
              "
              @click="section = item.id"
            >
              <span
                v-if="section === item.id"
                class="absolute inset-y-2 left-0 w-[3px] rounded-full bg-gradient-to-b from-[#ff5e9c] via-[#ff9966] to-[#ffd27d]"
                aria-hidden="true"
              />
              <Icon :name="navIcons[item.id]" :class="section === item.id ? 'text-gold' : 'text-muted'" />
              <span>{{ item.label }}</span>
              <span v-if="item.id === 'versions' && newRelease" class="ml-auto size-2 rounded-full bg-gold shadow-[0_0_8px_rgba(255,94,156,0.75)]" :title="t('home.updateDot')" />
            </button>
          </nav>
          <span class="mt-auto" />
          <p v-if="prewarming" class="mx-1 mb-1 flex items-center gap-2 rounded-lg border border-warn/35 bg-warn/10 px-2.5 py-1.5 text-[12px] font-medium text-warn">
            <span class="size-2 animate-pulse rounded-full bg-warn" />
            {{ t("system.prewarming") }}
          </p>
          <p v-else-if="playing" class="mx-1 mb-1 flex items-center gap-2 rounded-lg border border-ok/25 bg-ok/10 px-2.5 py-1.5 text-[12px] font-medium text-ok">
            <span class="size-2 animate-pulse rounded-full bg-ok" />
            {{ t("footer.running") }}
          </p>
          <button
            v-if="state.kofi_url"
            class="group mx-0.5 mb-1.5 flex items-center gap-2.5 rounded-xl border border-gold/30 bg-gradient-to-r from-[#ff5e9c]/15 via-[#ff9966]/10 to-[#ffd27d]/10 px-3 py-2 text-left transition-colors hover:border-gold/55 hover:from-[#ff5e9c]/25 hover:to-[#ffd27d]/18"
            @click="openLink('kofi')"
          >
            <span class="grid size-7 shrink-0 place-items-center rounded-lg bg-gradient-to-br from-[#ff5e9c]/30 to-[#ff9966]/25 text-gold-soft transition-transform group-hover:scale-105">
              <Icon name="cup" :size="15" />
            </span>
            <span class="min-w-0 flex-1">
              <span class="block truncate text-[12px] font-semibold leading-tight text-ivory">{{ t("nav.kofiSupport") }}</span>
              <span class="block truncate text-[10.5px] leading-tight text-secondary">{{ t("nav.kofiSubtitle") }}</span>
            </span>
          </button>
          <div class="my-1 h-px bg-line/70" />
          <div class="flex flex-col gap-0.5">
            <button :class="linkButton" :disabled="!state.fluxer_url" @click="openLink('fluxer')">
              <Icon name="community" :size="14" />{{ t("nav.community") }}
            </button>
            <button :class="linkButton" :disabled="!state.docs_url" @click="openLink('docs')">
              <Icon name="book" :size="14" />{{ t("header.docs") }}
            </button>
            <button :class="linkButton" :disabled="!state.github_url" @click="openLink('github')">
              <Icon name="github" :size="14" />{{ t("header.github") }}
            </button>
            <button :class="linkButton" @click="tour = true"><Icon name="tour" :size="14" />{{ t("header.tour") }}</button>
          </div>
        </aside>

        <main class="min-h-0 overflow-y-auto px-6 py-5" :style="background ? { backgroundImage: `linear-gradient(rgba(11, 7, 20, 0.78), rgba(11, 7, 20, 0.92)), url(${background})`, backgroundSize: 'cover', backgroundPosition: 'center' } : undefined">
          <div v-if="crash" class="mb-4 rounded-xl border border-bad bg-elevated px-4 py-3">
            <p class="text-[14px] text-ivory">{{ t("crash.title") }}</p>
            <p class="mt-1 text-[12px] tabular-nums text-secondary">
              {{ t("crash.body", { code: String(crash.exit_code), hex: exitCodeHex(crash.exit_code) }) }}
            </p>
            <p v-if="crashHint" class="mt-2 text-[12px] leading-5 text-warn">{{ crashHint }}</p>
            <div class="mt-3 flex flex-wrap gap-2">
              <button class="oly-btn" :disabled="!canPlay" :title="t('home.safeHelp')" @click="play(true)">{{ t("home.safePlay") }}</button>
              <button class="oly-btn" @click="openPath('log')">{{ t("crash.openLog") }}</button>
              <button class="oly-btn" :disabled="busy" @click="zipLogs">{{ t("crash.zipLogs") }}</button>
              <button class="oly-btn" @click="copyCrashSummary">{{ crashCopied ? t("support.copied") : t("crash.copySummary") }}</button>
              <button class="oly-btn" @click="crash = null">{{ t("crash.dismiss") }}</button>
            </div>
          </div>
          <Transition name="oly-page" mode="out-in">
            <component :is="pages[section]" :key="section" />
          </Transition>
        </main>
      </div>
    </template>

    <SplashScreen
      v-if="splash"
      :ready="state != null"
      :lines="splashLines"
      :error="startError"
      @done="afterSplash"
      @retry="start"
      @open="openFromSplash"
      @close="getCurrentWindow().close()"
    />
    <Onboarding v-if="tour && !splash" @done="finishTour" />
    <CacheConfirmModal
      v-if="confirmCache && state"
      :bytes="state.cache_bytes"
      @cancel="confirmCache = false"
      @confirm="clearCache"
    />
    <Transition name="oly-page">
      <div
        v-if="toastVisible && toastText"
        class="fixed bottom-4 right-5 z-50 flex max-w-sm items-center gap-2.5 rounded-xl border border-line bg-elevated/95 px-3.5 py-2.5 text-[12px] text-ivory shadow-xl backdrop-blur-md"
        role="status"
      >
        <span class="size-1.5 shrink-0 rounded-full bg-gold" />
        <span class="min-w-0 flex-1 leading-4">{{ toastText }}</span>
        <button class="shrink-0 text-muted hover:text-ivory" @click="hideToast" :aria-label="t('header.close')">
          <Icon name="close" :size="13" />
        </button>
      </div>
    </Transition>
  </div>
</template>
