<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { locale, t, translateCode } from "../i18n";
import { exitCodeHex, formatBytes, type Report, type ReportFile, type ReportKind } from "../types";
import { injectLauncher } from "../composables/useLauncher";
import Icon, { type IconName } from "./Icon.vue";

const emit = defineEmits<{ close: [] }>();
const { state, config, session, reporting, openLink } = injectLauncher();

const KINDS: { id: ReportKind; icon: IconName }[] = [
  { id: "wont_open", icon: "folder" },
  { id: "crash", icon: "alert" },
  { id: "slow", icon: "clock" },
  { id: "picture", icon: "gpu" },
  { id: "other", icon: "info" },
  { id: "idea", icon: "bolt" },
];
/** GitHub refuses a longer address, and Windows does not open one. */
const URL_LIMIT = 1900;
/** What GitHub takes in one attached ZIP. */
const ATTACH_LIMIT = 25 * 1024 * 1024;

const kind = ref<ReportKind | "">(reporting.value || "");
const step = ref(kind.value ? 2 : 1);
const words = ref("");
const files = ref<ReportFile[]>([]);
const loading = ref(false);
const fileError = ref("");
const error = ref("");
const sending = ref(false);
/** Where it went, once it did. */
const sent = ref<"" | "github" | "fluxer">("");
const made = ref<Report | null>(null);

const chosen = computed(() => files.value.filter((file) => file.on).map((file) => file.name));

/** The settings that are not the usual ones, as the maintainer reads them. */
const settings = computed(() => {
  const current = config.value;
  if (!current) return "";
  const usual: Partial<Record<keyof typeof current, unknown>> = {
    display_mode: "Borderless", fps_cap: "Unset", dred: false, d3d12_debug: false, shader_opt_639: true,
    stream_budget_mb: null, upscaler: "Auto", upscaler_scale: "Auto", frame_generator: "Auto",
    frame_generation: "Auto", fsr_fg_version: "Default", anti_lag: "Auto",
  };
  const changed = (Object.keys(usual) as (keyof typeof current)[])
    .filter((key) => current[key] !== usual[key])
    .map((key) => `${key}=${current[key]}`);
  return [current.profile, ...changed].join(", ");
});

/** Everything that is sent as text, and what the user sees before sending. */
function compose(said: string) {
  const current = state.value;
  if (!current || !kind.value) return "";
  const lines = [`**${t(`report.kind.${kind.value}`)}**`, "", said.trim(), "", `- VectraSeco v${current.version}`];
  if (kind.value !== "idea") {
    const { host } = current;
    lines.push(
      `- ${host.gpu || "?"}, ${host.vram_gb} GB`,
      `- ${host.cpu || "?"}, ${host.ram_gb} GB`,
      `- ${host.os}`,
      `- ${settings.value}`,
    );
    const last = session.value;
    if (last && last.exit_code != null) {
      const minutes = Math.round((last.seconds ?? 0) / 60);
      const fps = last.avg_fps ? `, ${last.avg_fps.toFixed(0)} FPS` : "";
      lines.push(`- ${t("home.lastSession")}: ${minutes} min, 0x${exitCodeHex(last.exit_code)}${fps}`);
    }
  }
  return lines.join("\n");
}
const text = computed(() => compose(words.value));

function issueUrl() {
  const page = (said: string) => {
    const query = new URLSearchParams({
      template: "launcher_report.yml",
      title: `[Launcher] ${t(`report.kind.${kind.value}`)}: ${words.value.trim().replace(/\s+/g, " ").slice(0, 60)}`,
      report: compose(said),
    });
    return `${state.value?.github_url}/issues/new?${query}`;
  };
  let said = words.value;
  while (said && page(said).length > URL_LIMIT) said = said.slice(0, -20);
  return page(said);
}

async function gather() {
  loading.value = true;
  fileError.value = "";
  try {
    files.value = await invoke<ReportFile[]>("draft_report");
  } catch (e) {
    files.value = [];
    fileError.value = translateCode(String(e));
  } finally {
    loading.value = false;
  }
}

function pick(id: ReportKind) {
  kind.value = id;
  step.value = 2;
}
function review() {
  if (!words.value.trim()) return;
  step.value = 3;
  if (kind.value !== "idea" && !files.value.length) void gather();
}

async function send(to: "github" | "fluxer") {
  sending.value = true;
  error.value = "";
  try {
    // Kept with the text whole: the address may have cut it. Pasting works for both.
    await navigator.clipboard.writeText(text.value).catch(console.warn);
    if (chosen.value.length && !made.value) {
      made.value = await invoke<Report>("make_report", { files: chosen.value, words: text.value });
    }
    if (to === "github") await invoke("open_external", { url: issueUrl() });
    else await openLink("fluxer");
    sent.value = to;
  } catch (e) {
    error.value = translateCode(String(e));
  } finally {
    sending.value = false;
  }
}

const box = ref<HTMLElement>();
const field = ref<HTMLTextAreaElement>();
watch(step, async () => {
  await nextTick();
  (step.value === 2 ? field.value : box.value)?.focus();
});
function onKey(event: KeyboardEvent) {
  if (event.key === "Escape" && !sending.value) emit("close");
}
onMounted(() => {
  window.addEventListener("keydown", onKey);
  (field.value ?? box.value)?.focus();
});
onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKey);
  void invoke("discard_report").catch(console.warn);
});

const heading = computed(() => (sent.value ? t("report.done") : t(`report.step${step.value}`)));
const placeholder = computed(() => t(kind.value === "idea" ? "report.ideaHint" : "report.wordsHint"));
const size = (bytes: number) => formatBytes(bytes);
</script>

<template>
  <div class="absolute inset-0 z-20 flex items-center justify-center bg-navy/85 px-8 py-6">
    <div
      ref="box"
      class="flex max-h-full w-full max-w-[640px] flex-col border border-line bg-panel shadow-2xl outline-none"
      role="dialog"
      aria-modal="true"
      tabindex="-1"
      :aria-label="t('report.open')"
      :lang="locale"
    >
      <div class="flex items-center gap-3 px-6 pb-3 pt-5">
        <h2 class="font-display min-w-0 flex-1 text-[28px] leading-tight text-ivory">{{ heading }}</h2>
        <span v-if="!sent" class="text-[13px] tabular-nums text-secondary">{{ step }}/3</span>
        <button
          class="grid size-8 place-items-center text-secondary hover:text-ivory"
          :title="t('header.close')"
          :aria-label="t('header.close')"
          @click="emit('close')"
        >
          <Icon name="close" :size="15" />
        </button>
      </div>

      <div class="min-h-0 flex-1 overflow-y-auto px-6 pb-2 text-[14px] leading-6 text-secondary">
        <template v-if="sent">
          <p v-if="sent === 'github'">{{ made ? t("report.doneGithubFile", { file: made.name }) : t("report.doneGithub") }}</p>
          <p v-else>{{ made ? t("report.doneFluxerFile", { file: made.name }) : t("report.doneFluxer") }}</p>
          <p v-if="made && made.bytes > ATTACH_LIMIT" class="mt-2 text-warn">{{ t("report.tooBig", { size: size(made.bytes) }) }}</p>
        </template>

        <div v-else-if="step === 1" class="grid grid-cols-2 gap-3">
          <button
            v-for="item in KINDS"
            :key="item.id"
            class="flex items-center gap-3 bg-elevated px-4 py-3.5 text-left text-[15px] font-semibold text-ivory hover:bg-[#40206a]"
            @click="pick(item.id)"
          >
            <Icon :name="item.icon" :size="20" class="text-gold-soft" />{{ t(`report.kind.${item.id}`) }}
          </button>
        </div>

        <template v-else-if="step === 2">
          <label class="block font-semibold text-ivory" for="report-words">{{ t(`report.kind.${kind}`) }}</label>
          <textarea
            id="report-words"
            ref="field"
            v-model="words"
            rows="5"
            maxlength="800"
            class="mt-2 block w-full resize-none rounded-md border border-line bg-elevated px-3 py-2 text-[14px] leading-6 text-ivory outline-none focus:border-gold-soft"
            :placeholder="placeholder"
          />
          <p class="mt-2 text-[13px]">{{ t("report.wordsWarn") }}</p>
        </template>

        <template v-else>
          <p class="text-[13px] font-semibold text-ivory">{{ t("report.textTitle") }}</p>
          <pre class="notes mt-1.5 max-h-36 overflow-y-auto whitespace-pre-wrap bg-elevated px-3 py-2 font-sans text-[13px] leading-5">{{ text }}</pre>
          <template v-if="kind !== 'idea'">
            <p class="mt-3 text-[13px] font-semibold text-ivory">{{ t("report.filesTitle") }}</p>
            <p v-if="loading" class="mt-1.5 text-[13px]">{{ t("report.gathering") }}</p>
            <p v-else-if="fileError" class="mt-1.5 text-[13px] text-warn">{{ t("report.noFiles", { detail: fileError }) }}</p>
            <div v-else class="mt-1.5 max-h-40 overflow-y-auto bg-elevated px-3 py-1.5">
              <label v-for="file in files" :key="file.name" class="flex cursor-pointer items-center gap-2.5 py-1 text-[13px]">
                <input v-model="file.on" type="checkbox" :disabled="made != null" />
                <span class="min-w-0 flex-1 truncate" :class="file.on ? 'text-ivory' : ''" :title="file.name">{{ file.name }}</span>
                <span class="shrink-0 tabular-nums">{{ size(file.bytes) }}</span>
              </label>
            </div>
          </template>
          <p class="mt-3 flex items-start gap-2 text-[13px] leading-5 text-ivory">
            <Icon name="info" :size="16" class="mt-0.5 text-gold-soft" />{{ t("report.public") }}
          </p>
        </template>
        <p v-if="error" class="mt-2 text-[13px] text-bad">{{ error }}</p>
      </div>

      <div class="flex flex-wrap items-center gap-2 px-6 pb-5 pt-3">
        <button v-if="step > 1 && !sent" class="oly-btn" :disabled="sending" @click="step -= 1">{{ t("onboard.back") }}</button>
        <span class="flex-1" />
        <button v-if="sent" data-first class="oly-btn-main" @click="emit('close')">{{ t("header.close") }}</button>
        <button v-else-if="step === 2" data-first class="oly-btn-main" :disabled="!words.trim()" @click="review">{{ t("onboard.continue") }}</button>
        <template v-else-if="step === 3">
          <button class="oly-btn" :disabled="sending || loading || !state?.fluxer_url" @click="send('fluxer')">
            <Icon name="users" :size="15" />{{ t("report.toFluxer") }}
          </button>
          <button data-first class="oly-btn-main" :disabled="sending || loading || !state?.github_url" @click="send('github')">
            <Icon name="github" :size="15" />{{ t("report.toGithub") }}
          </button>
        </template>
      </div>
    </div>
  </div>
</template>
