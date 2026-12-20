<script setup lang="ts" generic="T">
defineProps<{ modelValue: T; options: { value: T; label: string }[] }>();
defineEmits<{ "update:modelValue": [value: T] }>();
</script>

<template>
  <div class="inline-flex flex-wrap justify-end gap-0.5 rounded-lg border border-line bg-navy p-0.5">
    <button
      v-for="option in options"
      :key="String(option.value)"
      class="rounded-md px-2.5 py-1 text-[12px] tabular-nums"
      :class="option.value === modelValue ? 'bg-gold font-semibold text-navy' : 'text-secondary hover:text-ivory'"
      :aria-pressed="option.value === modelValue"
      @click="$emit('update:modelValue', option.value)"
    >
      {{ option.label }}
    </button>
  </div>
</template>
