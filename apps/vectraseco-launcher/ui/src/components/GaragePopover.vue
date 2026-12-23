<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import { t } from "../i18n";
import { paint, PAINTS, SCENERIES, scenery, setGarage, type Paint } from "../composables/useGarage";
import Icon from "./Icon.vue";

const open = ref(false);
const root = ref<HTMLElement>();
const button = ref<HTMLButtonElement>();
const paints = Object.keys(PAINTS) as Paint[];

async function close() {
  open.value = false;
  await nextTick();
  button.value?.focus();
}
function onKey(event: KeyboardEvent) {
  if (open.value && event.key === "Escape") void close();
}
function onPointer(event: PointerEvent) {
  if (open.value && !root.value?.contains(event.target as Node)) open.value = false;
}
onMounted(() => {
  window.addEventListener("keydown", onKey);
  window.addEventListener("pointerdown", onPointer);
});
onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKey);
  window.removeEventListener("pointerdown", onPointer);
});
</script>

<template>
  <div ref="root" class="flex flex-col items-end">
    <button
      ref="button"
      class="flex h-9 items-center gap-2 bg-navy/80 px-3 text-[13px] font-semibold text-ivory hover:bg-elevated"
      :aria-expanded="open"
      @click="open = !open"
    >
      <Icon name="sliders" :size="16" />{{ t("garage.title") }}
    </button>
    <div v-if="open" class="mt-2 w-[300px] border border-line bg-panel p-4 shadow-2xl" role="dialog" :aria-label="t('garage.title')">
      <p class="text-[13px] font-semibold text-ivory">{{ t("garage.paint") }}</p>
      <div class="mt-2 flex gap-2">
        <button
          v-for="name in paints"
          :key="name"
          class="size-9 border-2"
          :class="paint === name ? 'border-gold-soft' : 'border-line hover:border-ivory'"
          :style="{ background: `linear-gradient(135deg, ${PAINTS[name][2]}, ${PAINTS[name][1]} 45%, ${PAINTS[name][0]})` }"
          :title="t(`garage.paint.${name}`)"
          :aria-label="t(`garage.paint.${name}`)"
          :aria-pressed="paint === name"
          @click="setGarage({ paint: name })"
        />
      </div>
      <p class="mt-4 text-[13px] font-semibold text-ivory">{{ t("garage.scenery") }}</p>
      <div class="mt-2 grid grid-cols-2 gap-2">
        <button
          v-for="name in SCENERIES"
          :key="name"
          class="px-3 py-2 text-left text-[13px] font-semibold"
          :class="scenery === name ? 'bg-gold text-navy' : 'bg-elevated text-ivory hover:bg-[#40206a]'"
          :title="name === 'auto' ? t('garage.autoHelp') : undefined"
          :aria-pressed="scenery === name"
          @click="setGarage({ scenery: name })"
        >
          {{ t(`garage.scenery.${name}`) }}
        </button>
      </div>
    </div>
  </div>
</template>
