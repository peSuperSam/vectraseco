<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { onMounted, ref } from "vue";
import { t, translateCode } from "../i18n";
import { injectLauncher } from "../composables/useLauncher";

const emit = defineEmits<{ changed: [] }>();
const { reloadState } = injectLauncher();
const names = ref<string[]>([]);
const name = ref("");
const asking = ref("");
const confirmReset = ref(false);
const message = ref("");

async function run(command: string, args: Record<string, unknown>, done: string) {
  try {
    await invoke(command, args);
    message.value = done;
    names.value = await invoke<string[]>("list_profiles");
  } catch (e) {
    message.value = translateCode(String(e));
  }
}

async function change(command: string, args: Record<string, unknown>) {
  await run(command, args, t("profiles.applied"));
  await reloadState();
  emit("changed");
}

function confirmed(key: string, action: () => unknown) {
  if (asking.value !== key) {
    asking.value = key;
    return;
  }
  asking.value = "";
  action();
}

function confirmedReset() {
  if (!confirmReset.value) {
    confirmReset.value = true;
    return;
  }
  confirmReset.value = false;
  void change("reset_config", {});
}

async function update(profile: string) {
  await run("save_profile", { name: profile }, t("profiles.updated"));
}

async function save() {
  if (!name.value.trim()) return;
  await run("save_profile", { name: name.value }, t("profiles.saved"));
  name.value = "";
}

onMounted(async () => {
  try {
    names.value = await invoke<string[]>("list_profiles");
  } catch (e) {
    message.value = translateCode(String(e));
  }
});
</script>

<template>
  <div class="oly-card mt-4 p-4">
    <p class="text-[13px] font-semibold text-ivory">{{ t("profiles.title") }}</p>
    <p class="mt-0.5 text-[11px] leading-5 text-muted">{{ t("profiles.help") }}</p>
    <div v-for="profile in names" :key="profile" class="mt-2 flex items-center gap-2 text-[12px] text-secondary">
      <span class="min-w-0 flex-1 truncate">{{ profile }}</span>
      <button class="oly-btn" @click="change('apply_profile', { name: profile })">{{ t("profiles.use") }}</button>
      <button class="oly-btn" @click="update(profile)">{{ t("profiles.update") }}</button>
      <button
        class="oly-btn"
        @click="confirmed(profile, () => run('delete_profile', { name: profile }, ''))"
        @blur="asking = ''"
      >
        {{ asking === profile ? t("support.deleteConfirm") : t("profiles.delete") }}
      </button>
    </div>
    <div class="mt-3 flex flex-wrap items-center gap-2">
      <input
        v-model="name"
        maxlength="40"
        class="rounded-lg border border-line bg-elevated px-3 py-1.5 text-[12px] text-ivory"
        :placeholder="t('profiles.name')"
        :aria-label="t('profiles.name')"
        @keyup.enter="save"
      />
      <button class="oly-btn" :disabled="!name.trim()" @click="save">{{ t("profiles.save") }}</button>
      <button class="oly-btn ml-auto" @click="confirmedReset" @blur="confirmReset = false">
        {{ confirmReset ? t("profiles.resetConfirm") : t("profiles.reset") }}
      </button>
    </div>
    <p v-if="message" class="mt-2 text-[11px] text-muted">{{ message }}</p>
  </div>
</template>
