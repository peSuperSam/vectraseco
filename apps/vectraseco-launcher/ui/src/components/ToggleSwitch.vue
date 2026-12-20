<script setup lang="ts">
defineProps<{ modelValue: boolean }>();
const emit = defineEmits<{ "update:modelValue": [value: boolean] }>();
</script>

<template>
  <button
    type="button"
    role="switch"
    :aria-checked="modelValue"
    class="relative h-5.5 w-10 shrink-0 rounded-full border motion-reduce:transition-none"
    :class="modelValue ? 'border-gold bg-gold shadow-[0_0_12px_rgba(245,166,35,0.25)]' : 'border-line bg-elevated'"
    @click="emit('update:modelValue', !modelValue)"
  >
    <span
      class="absolute left-0.5 top-0.5 size-4 rounded-full transition-transform duration-150 motion-reduce:transition-none"
      :class="modelValue ? 'translate-x-[18px] bg-ivory' : 'translate-x-0 bg-muted'"
    />
  </button>
</template>
