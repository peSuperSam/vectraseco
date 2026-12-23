<script setup lang="ts">
import { computed, ref } from "vue";
import { languageOptions, t, translateCode } from "../../i18n";
import type { LauncherConfig } from "../../types";
import { injectLauncher } from "../../composables/useLauncher";
import { currentGoal } from "../../goals";
import GoalCards from "../GoalCards.vue";
import Icon from "../Icon.vue";
import Segmented from "../Segmented.vue";
import SettingRow from "../SettingRow.vue";
import ToggleSwitch from "../ToggleSwitch.vue";
import UserEnvEditor from "../UserEnvEditor.vue";
import ProfilesCard from "../ProfilesCard.vue";
import KeysEditor from "../KeysEditor.vue";
import { background, clearBackground, pickBackground } from "../../composables/useBackground";

const {
  state, showDlss, showAntiLag, streamCustom, advice, advising, playing,
  choose, chooseLanguage, chooseStream, applyCustomStream, recommend,
} = injectLauncher();

const tab = ref<"general" | "image" | "advanced" | "profiles">("general");
const tabs = computed(() => [
  { id: "general" as const, label: t("settings.tabGeneral") },
  { id: "image" as const, label: t("settings.tabImage") },
  { id: "advanced" as const, label: t("settings.tabAdvanced") },
  { id: "profiles" as const, label: t("settings.tabProfiles") },
]);
/** Bumped to read user.env again after a profile rewrote it. */
const revision = ref(0);
const backgroundError = ref("");
async function chooseBackground() {
  backgroundError.value = "";
  try {
    await pickBackground();
  } catch (e) {
    backgroundError.value = translateCode(String(e));
  }
}
async function removeBackground() {
  backgroundError.value = "";
  try {
    await clearBackground();
  } catch (e) {
    backgroundError.value = translateCode(String(e));
  }
}

/** Value and label pairs; a label starting with a dot is a translation key. */
function options<T>(...pairs: [T, string][]) {
  return pairs.map(([value, label]) => ({
    value,
    label: label.startsWith(".") ? t(`settings${label}`) : label,
  }));
}

const upscalers = computed(() => {
  const list = options<LauncherConfig["upscaler"]>(["Auto", ".auto"], ["Off", ".off"], ["Fsr", "FSR"]);
  if (showDlss.value) list.push({ value: "Dlss", label: "DLSS" });
  return list;
});
const generators = computed(() => {
  const list = options<LauncherConfig["frame_generator"]>(["Auto", ".auto"], ["Off", ".off"], ["Fsr", "FSR"], ["Mvfg", "MVFG"]);
  if (showDlss.value) list.push({ value: "Dlss", label: "DLSS" });
  return list;
});

/** Rows for something that is off are left out. */
const upscaling = computed(() => state.value?.config.upscaler !== "Off");
const generating = computed(() => state.value?.config.frame_generation !== "Off");
const fsrFrames = computed(() => generating.value && ["Auto", "Fsr"].includes(state.value?.config.frame_generator ?? ""));

const tools = [
  { key: "shader_opt_639", title: "advanced.shaderOpt", help: "help.shaderOpt", diag: false },
  { key: "dred", title: "advanced.dred", help: "help.dred", diag: true },
  { key: "d3d12_debug", title: "advanced.d3d12", help: "help.d3d12", diag: true },
] as const;

const select = "rounded-lg border border-line bg-elevated px-3 py-1.5 text-[12px] text-ivory";
const heading = "mb-2 mt-5 text-[11px] font-semibold uppercase tracking-wider text-muted";
const card = "oly-card divide-y divide-line/60 px-4";
</script>

<template>
  <section v-if="state">
    <h1 class="font-display text-[28px] font-bold uppercase leading-none tracking-[0.02em] text-ivory">{{ t("settings.title") }}</h1>
    <h2 class="font-display mt-4 text-[21px] text-ivory">{{ t("goal.title") }}</h2>
    <GoalCards class="mt-2.5" />

    <div class="mt-6 flex items-baseline gap-3">
      <h2 class="font-display text-[21px] text-ivory">{{ t("goal.customize") }}</h2>
      <p v-if="!currentGoal(state.config, state.host)" class="text-[13px] text-secondary">{{ t("goal.custom") }}</p>
    </div>
    <div class="mt-2.5 flex flex-wrap gap-1.5 rounded-xl border border-line bg-elevated/50 p-1">
      <button
        v-for="item in tabs"
        :key="item.id"
        class="rounded-lg px-3.5 py-1.5 text-[12px] font-medium transition"
        :class="tab === item.id ? 'bg-gold/15 text-ivory' : 'text-muted hover:text-ivory'"
        @click="tab = item.id"
      >
        {{ item.label }}
      </button>
    </div>

    <template v-if="tab === 'general'">
      <h2 :class="heading">{{ t("settings.groupGeneral") }}</h2>
      <div :class="card">
        <SettingRow :title="t('settings.display')" :body="t('help.display')">
          <Segmented
            :model-value="state.config.display_mode"
            :options="options<LauncherConfig['display_mode']>(['Borderless', '.borderless'], ['Windowed', '.windowed'])"
            @update:model-value="choose('display_mode', $event)"
          />
        </SettingRow>
        <SettingRow :title="t('settings.fps')" :body="t('help.fps')">
          <Segmented
            :model-value="state.config.fps_cap"
            :options="options<LauncherConfig['fps_cap']>(['Fps30', '30'], ['Fps40', '40'], ['Fps60', '60'], ['Unset', '.fpsUnlock'])"
            @update:model-value="choose('fps_cap', $event)"
          />
        </SettingRow>
        <SettingRow :title="t('settings.language')" :body="t('help.language')">
          <select
            :class="select"
            :value="state.config.language"
            @change="chooseLanguage(($event.target as HTMLSelectElement).value)"
          >
            <option v-for="option in languageOptions" :key="option.id" :value="option.id">{{ t(option.labelKey) }}</option>
          </select>
        </SettingRow>
        <SettingRow :title="t('settings.afterPlay')" :body="t('help.afterPlay')">
          <Segmented
            :model-value="state.config.post_launch"
            :options="options<LauncherConfig['post_launch']>(['Minimize', '.minimize'], ['Close', '.close'], ['KeepOpen', '.keep'])"
            @update:model-value="choose('post_launch', $event)"
          />
        </SettingRow>
      </div>

      <h2 :class="heading">{{ t("settings.groupExperience") }}</h2>
      <div :class="card">
        <SettingRow :title="t('settings.skipIntro')" :body="t('help.skipIntro')">
          <ToggleSwitch :model-value="state.config.skip_intro" :aria-label="t('settings.skipIntro')" @update:model-value="choose('skip_intro', $event)" />
        </SettingRow>
        <SettingRow :title="t('settings.trainer')" :body="t('help.trainer')">
          <ToggleSwitch :model-value="state.config.trainer" :aria-label="t('settings.trainer')" @update:model-value="choose('trainer', $event)" />
        </SettingRow>
        <SettingRow :title="t('settings.ds')" :body="t('help.ds')">
          <ToggleSwitch :model-value="state.config.ds_triggers" :aria-label="t('settings.ds')" @update:model-value="choose('ds_triggers', $event)" />
        </SettingRow>
        <SettingRow :title="t('settings.prompts')" :body="t('help.prompts')">
          <Segmented
            :model-value="state.config.prompts"
            :options="options<LauncherConfig['prompts']>(['Auto', '.promptsAuto'], ['Keys', '.promptsKeys'], ['Xbox', '.promptsXbox'], ['PlayStation', '.promptsPlayStation'])"
            @update:model-value="choose('prompts', $event)"
          />
        </SettingRow>
      </div>

      <div class="oly-card mt-4 flex items-center gap-3 p-4">
        <div class="min-w-0 flex-1">
          <p class="text-[13px] font-semibold text-ivory">{{ t("background.title") }}</p>
          <p class="text-[11px] leading-5 text-muted">{{ backgroundError || t("background.help") }}</p>
        </div>
        <button class="oly-btn" @click="chooseBackground">{{ t("background.pick") }}</button>
        <button v-if="background" class="oly-btn" @click="removeBackground">{{ t("background.remove") }}</button>
      </div>
    </template>

    <template v-else-if="tab === 'image'">
      <h2 :class="heading">{{ t("settings.groupGraphics") }}</h2>
      <div :class="card">
        <SettingRow :title="t('settings.upscaler')" :body="t('help.upscaler')">
          <Segmented :model-value="state.config.upscaler" :options="upscalers" @update:model-value="choose('upscaler', $event)" />
        </SettingRow>
        <SettingRow v-if="upscaling" :title="t('settings.upscalerScale')" :body="t('help.upscalerScale')">
          <select
            :class="select"
            :value="state.config.upscaler_scale"
            @change="choose('upscaler_scale', ($event.target as HTMLSelectElement).value as LauncherConfig['upscaler_scale'])"
          >
            <option value="Auto">{{ t("settings.auto") }}</option>
            <option value="Native">{{ t("settings.native") }}</option>
            <option value="UltraQuality">{{ t("settings.ultraQuality") }}</option>
            <option value="Quality">{{ t("settings.quality") }}</option>
            <option value="Balanced">{{ t("settings.balanced") }}</option>
            <option value="Performance">{{ t("settings.performance") }}</option>
          </select>
        </SettingRow>
        <SettingRow :title="t('settings.frameGeneration')" :body="t('help.frameGeneration')">
          <Segmented
            :model-value="state.config.frame_generation"
            :options="options<LauncherConfig['frame_generation']>(['Auto', '.auto'], ['Off', '.off'], ['X2', '2x'], ['X3', '3x'], ['X4', '4x'])"
            @update:model-value="choose('frame_generation', $event)"
          />
        </SettingRow>
        <SettingRow v-if="generating" :title="t('settings.frameGenerator')" :body="t('help.frameGenerator')">
          <Segmented :model-value="state.config.frame_generator" :options="generators" @update:model-value="choose('frame_generator', $event)" />
        </SettingRow>
        <SettingRow v-if="fsrFrames" :title="t('settings.fsrFg')" :body="t('help.fsrFg')">
          <Segmented
            :model-value="state.config.fsr_fg_version"
            :options="options<LauncherConfig['fsr_fg_version']>(['Default', '.fsrDefault'], ['3.1', '3.1'], ['4.0', '4.0'])"
            @update:model-value="choose('fsr_fg_version', $event)"
          />
        </SettingRow>
        <SettingRow v-if="showAntiLag" :title="t('settings.antiLag')" :body="t('help.antiLag')">
          <Segmented
            :model-value="state.config.anti_lag"
            :options="options<LauncherConfig['anti_lag']>(['Auto', '.auto'], ['On', '.on'], ['Off', '.off'])"
            @update:model-value="choose('anti_lag', $event)"
          />
        </SettingRow>
      </div>

      <div class="oly-card mt-4 p-4">
        <div class="flex flex-wrap items-center gap-2">
          <button class="oly-btn" :disabled="advising || !!state.play_block_reason" @click="recommend(false)">
            <Icon name="bolt" :size="14" />
            {{ t("settings.recommend") }}
          </button>
          <button v-if="advice" class="oly-btn" :disabled="advising || playing" @click="recommend(true)">
            {{ t("settings.apply") }}
          </button>
        </div>
        <p class="mt-2 text-[11px] leading-5 text-muted">{{ t("settings.recommendHelp") }}</p>
        <pre v-if="advice" class="notes mt-2 max-h-56 overflow-auto whitespace-pre-wrap font-mono text-[11px] leading-5 text-secondary">{{ advice }}</pre>
      </div>
    </template>

    <template v-else-if="tab === 'advanced'">
      <div class="mt-4" :class="card">
        <SettingRow :title="t('settings.streamBudget')" :body="t('help.streamBudget')">
          <div class="flex items-center gap-2">
            <button class="oly-btn" :class="{ '!border-gold !text-gold': state.config.stream_budget_mb == null }" @click="chooseStream(null)">
              {{ t("settings.streamDefault") }}
            </button>
            <input
              v-model="streamCustom"
              class="w-24 rounded-lg border bg-elevated px-3 py-1.5 text-[12px] text-ivory"
              :class="state.config.stream_budget_mb == null ? 'border-line' : 'border-gold'"
              inputmode="numeric"
              :aria-label="t('settings.streamCustom')"
              @change="applyCustomStream"
            />
            <span class="text-[11px] text-muted">MB</span>
          </div>
        </SettingRow>
        <SettingRow
          v-for="tool in tools"
          :key="tool.key"
          :title="`${t(tool.title)} · ${tool.diag ? t('settings.tagDiag') : t('settings.tagOpt')}`"
          :body="t(tool.help)"
        >
          <ToggleSwitch :model-value="state.config[tool.key]" :aria-label="t(tool.title)" @update:model-value="choose(tool.key, $event)" />
        </SettingRow>
        <UserEnvEditor :key="revision" />
      </div>
    </template>

    <template v-else-if="tab === 'profiles'">
      <div class="oly-card mt-4 flex flex-wrap items-center gap-x-5 gap-y-2 px-4 py-3 text-[12px] text-secondary">
        <span class="font-semibold text-ivory">{{ t("settings.inGameKeys") }}</span>
        <span><kbd class="rounded border border-line bg-elevated px-1.5 py-0.5 font-mono text-[11px] text-ivory">F9</kbd> {{ t("settings.keyF9") }}</span>
        <span><kbd class="rounded border border-line bg-elevated px-1.5 py-0.5 font-mono text-[11px] text-ivory">F10</kbd> {{ t("settings.keyF10") }}</span>
      </div>
      <KeysEditor />
      <ProfilesCard @changed="revision++" />
    </template>
  </section>
</template>
