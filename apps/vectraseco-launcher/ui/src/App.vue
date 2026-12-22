<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import { background, loadBackground } from "./composables/useBackground";
import { startGamepad } from "./composables/useGamepad";
import { provide } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import CacheConfirmModal from "./components/CacheConfirmModal.vue";
import Icon from "./components/Icon.vue";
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
import { exitCodeHex, formatBytes } from "./types";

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
const windowButton =
  "grid size-8 place-items-center rounded-md text-secondary hover:bg-elevated hover:text-ivory";
const closeButton =
  "grid size-8 place-items-center rounded-md text-secondary hover:bg-bad/90 hover:text-white";
const linkButton =
  "h-full whitespace-nowrap px-2 text-secondary hover:text-ivory disabled:text-muted";
</script>

<template>
  <div class="relative flex h-full flex-col bg-navy text-ivory">
    <template v-if="state">
      <header data-tauri-drag-region class="flex h-12 shrink-0 items-center gap-5 pl-5 pr-2">
        <Wordmark class="pointer-events-none" />
        <nav class="flex h-full">
          <button
            v-for="item in sections"
            :key="item.id"
            class="relative h-full rounded-none px-3 text-[14px] font-semibold"
            :class="section === item.id ? 'text-white shadow-[inset_0_-4px_0_var(--color-gold)]' : 'text-secondary hover:text-ivory'"
            :aria-current="section === item.id ? 'page' : undefined"
            @click="section = item.id"
          >
            {{ item.label }}
            <span v-if="item.id === 'versions' && newRelease" class="absolute right-0.5 top-3 size-2 rounded-full bg-gold-soft" :title="t('home.updateDot')" />
          </button>
        </nav>
        <span class="ml-auto flex shrink-0 items-center gap-1">
          <button
            class="mr-1 whitespace-nowrap px-2 py-1 text-[13px] tabular-nums"
            :class="updateCode === 'tag' || updateCode === 'restart' ? 'bg-gold-soft font-semibold text-navy' : 'text-secondary hover:text-ivory'"
            :title="updateLabel"
            @click="section = 'versions'"
          >
            v{{ state.version }}<template v-if="updateCode === 'tag' || updateCode === 'restart'"> · {{ updateLabel }}</template>
          </button>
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

      <main
        class="min-h-0 flex-1 overflow-y-auto"
        :class="section === 'home' ? '' : 'px-8 py-6'"
        :style="background ? { backgroundImage: `linear-gradient(rgba(33, 10, 58, 0.72), rgba(33, 10, 58, 0.92)), url(${background})`, backgroundSize: 'cover', backgroundPosition: 'center' } : undefined"
      >
        <div v-if="crash" class="border border-bad bg-elevated px-4 py-3" :class="section === 'home' ? 'mx-8 my-4' : 'mb-4'">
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

      <footer class="flex h-11 shrink-0 items-center gap-4 bg-panel pl-8 pr-6 text-[13px] text-secondary">
        <p v-if="prewarming || playing" class="flex min-w-0 items-center gap-2 font-semibold" :class="prewarming ? 'text-warn' : 'text-ok'">
          <span class="size-2 shrink-0 rounded-full" :class="prewarming ? 'bg-warn' : 'bg-ok'" />
          <span class="truncate">{{ prewarming ? t("system.prewarming") : t("footer.running") }}</span>
        </p>
        <template v-else>
          <span class="min-w-0 truncate" :title="state.host.gpu">{{ state.host.gpu || "—" }}<template v-if="state.host.vram_gb">, {{ state.host.vram_gb }} GB</template></span>
          <span v-if="state.host.ram_gb" class="whitespace-nowrap">{{ t("system.ram") }}: {{ state.host.ram_gb }} GB</span>
          <span class="whitespace-nowrap" :title="t('system.cache')">{{ t("footer.cache", { bytes: formatBytes(state.cache_bytes) }) }}</span>
        </template>
        <div class="-mr-2 ml-auto flex h-full shrink-0">
          <button :class="linkButton" :disabled="!state.fluxer_url" @click="openLink('fluxer')">{{ t("nav.community") }}</button>
          <button :class="linkButton" :disabled="!state.docs_url" @click="openLink('docs')">{{ t("header.docs") }}</button>
          <button :class="linkButton" :disabled="!state.github_url" @click="openLink('github')">{{ t("header.github") }}</button>
          <button :class="linkButton" @click="tour = true">{{ t("header.tour") }}</button>
          <button
            v-if="state.kofi_url"
            class="flex h-full items-center gap-1.5 whitespace-nowrap px-2 font-bold text-gold-soft hover:text-ivory"
            :title="t('nav.kofiSubtitle')"
            @click="openLink('kofi')"
          >
            <Icon name="cup" :size="15" />{{ t("nav.kofiSupport") }}
          </button>
        </div>
      </footer>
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
        class="fixed bottom-14 right-5 z-50 flex max-w-sm items-center gap-2.5 rounded-xl border border-line bg-elevated/95 px-3.5 py-2.5 text-[12px] text-ivory shadow-xl backdrop-blur-md"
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
