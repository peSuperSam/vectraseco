<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { computed, onMounted, ref } from "vue";
import { t, translateCode } from "../i18n";
import { injectLauncher } from "../composables/useLauncher";

const { state } = injectLauncher();
const text = ref("");
const saved = ref("");
const message = ref("");
const loaded = ref(false);
const query = ref("");
const dirty = computed(() => text.value !== saved.value);

/** Documented variables with a switch of their own; "" leaves the line out. */
const options: { name: string; values: string[] }[] = [
  { name: "SHARPEN_MODE", values: ["nis", "cas"] },
  { name: "HDR", values: ["1", "0"] },
  { name: "CONTROLS", values: ["mnk", "pad"] },
  { name: "DS_TRIGGER_STRENGTH", values: ["medium", "weak", "off"] },
  { name: "DS_HAPTICS", values: ["1", "0"] },
  { name: "DS_TOUCHPAD", values: ["map", "split", "off"] },
  { name: "DS_LIGHTBAR", values: ["off", "blue", "red", "amber", "magenta", "white"] },
  { name: "NO_MODS", values: ["1"] },
];

const filteredOptions = computed(() => {
  const q = query.value.trim().toLowerCase();
  if (!q) return options;
  return options.filter(
    (o) => o.name.toLowerCase().includes(q) || t(`env.${o.name}`).toLowerCase().includes(q),
  );
});

/** A line setting `name` under any of the prefixes. */
const lineFor = (name: string) => new RegExp(`^\\s*(VSECO|OLYPORT|LARP)_${name}\\s*=(.*)$`, "i");

function current(name: string): string {
  let value = "";
  for (const line of text.value.split("\n")) {
    const found = lineFor(name).exec(line);
    if (found) value = found[2].trim().replace(/^"(.*)"$/, "$1");
  }
  return value;
}

async function pick(name: string, value: string) {
  const lines = text.value.split("\n").filter((line) => !lineFor(name).test(line));
  while (lines.length && !lines[lines.length - 1].trim()) lines.pop();
  if (value) lines.push(`VSECO_${name}=${value}`);
  text.value = lines.length ? `${lines.join("\n")}\n` : "";
  await save();
}

onMounted(async () => {
  try {
    text.value = saved.value = (await invoke<string>("read_user_env")).replace(/\r\n/g, "\n");
    loaded.value = true;
  } catch (e) {
    message.value = translateCode(String(e));
  }
});

async function save() {
  try {
    const warnings = await invoke<string[]>("save_user_env", { text: text.value });
    saved.value = text.value;
    if (state.value) state.value.user_env = true;
    message.value = warnings.length ? warnings.join("\n") : t("advanced.userEnvSaved");
  } catch (e) {
    message.value = translateCode(String(e));
  }
}
</script>

<template>
  <div class="py-3">
    <input
      v-model="query"
      type="search"
      class="mb-3 w-full rounded-lg border border-line bg-elevated px-3 py-1.5 text-[12px] text-ivory placeholder:text-muted"
      :placeholder="t('env.search')"
    />
    <div v-for="option in filteredOptions" :key="option.name" class="mb-3 flex items-center gap-3">
      <div class="min-w-0 flex-1">
        <p class="text-[13px] text-ivory">{{ t(`env.${option.name}`) }}</p>
        <p class="text-[11px] leading-5 text-muted">{{ t(`env.${option.name}.help`) }}</p>
      </div>
      <select
        class="rounded-lg border border-line bg-elevated px-3 py-1.5 text-[12px] text-ivory"
        :value="current(option.name)"
        :disabled="!loaded"
        :aria-label="t(`env.${option.name}`)"
        @change="pick(option.name, ($event.target as HTMLSelectElement).value)"
      >
        <option value="">{{ t("env.default") }}</option>
        <option v-for="value in option.values" :key="value" :value="value">{{ t(`env.value.${value}`) }}</option>
        <option v-if="current(option.name) && !option.values.includes(current(option.name))" :value="current(option.name)">
          {{ current(option.name) }}
        </option>
      </select>
    </div>

    <p class="mt-4 text-[13px] text-ivory">{{ t("advanced.userEnv") }}</p>
    <p class="mt-0.5 text-[11px] leading-5 text-muted">{{ t("advanced.userEnvBody") }}</p>
    <textarea
      v-model="text"
      class="mt-2 h-36 w-full rounded-lg border border-line bg-elevated p-3 font-mono text-[12px] text-ivory"
      spellcheck="false"
      placeholder="VSECO_..."
      :aria-label="t('advanced.userEnv')"
      :disabled="!loaded"
    ></textarea>
    <div class="mt-2 flex items-start gap-3">
      <button class="oly-btn" :disabled="!loaded || !dirty" @click="save">{{ t("advanced.userEnvSave") }}</button>
      <span class="whitespace-pre-wrap text-[11px] leading-5 text-muted">{{ message }}</span>
    </div>
  </div>
</template>
