<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { computed } from "vue";
import { locale } from "../i18n";

/** Headings, list items, inline bold, code spans, links and `<!-- lang:xx -->` blocks. */
const props = defineProps<{ text: string }>();

interface Span {
  kind: "text" | "bold" | "code" | "link";
  text: string;
  href?: string;
}

function selectLanguage(raw: string): string {
  const blocks = new Map<string, string>();
  const re = /<!--\s*lang:([a-zA-Z-]+)\s*-->([\s\S]*?)<!--\s*\/lang\s*-->/g;
  for (const m of raw.matchAll(re)) {
    blocks.set(m[1].toLowerCase(), m[2].trim());
  }
  if (blocks.size === 0) return raw;
  const active = locale.value.toLowerCase();
  const short = active.split("-")[0];
  return (
    blocks.get(active)
    ?? blocks.get(short)
    ?? blocks.get("en")
    ?? blocks.values().next().value
    ?? raw
  );
}

function openLink(href: string) {
  void invoke("open_external", { url: href });
}

function parseSpans(raw: string): Span[] {
  const spans: Span[] = [];
  const re = /(\[[^\]]+\]\(https?:\/\/[^)\s]+\)|\*\*[^*]+\*\*|`[^`]+`)/g;
  let last = 0;
  for (const match of raw.matchAll(re)) {
    const idx = match.index ?? 0;
    if (idx > last) spans.push({ kind: "text", text: raw.slice(last, idx) });
    const token = match[0];
    if (token.startsWith("[")) {
      const link = /^\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)$/.exec(token);
      if (link) spans.push({ kind: "link", text: link[1], href: link[2] });
      else spans.push({ kind: "text", text: token });
    } else if (token.startsWith("**")) {
      spans.push({ kind: "bold", text: token.slice(2, -2) });
    } else {
      spans.push({ kind: "code", text: token.slice(1, -1) });
    }
    last = idx + token.length;
  }
  if (last < raw.length) spans.push({ kind: "text", text: raw.slice(last) });
  return spans;
}

const lines = computed(() =>
  selectLanguage(props.text).split(/\r?\n/).map((raw) => {
    const heading = /^\s*#{1,6}\s+(.*)$/.exec(raw);
    if (heading) return { kind: "heading" as const, spans: parseSpans(heading[1]) };
    const item = /^\s*[-*+]\s+(.*)$/.exec(raw);
    if (item) return { kind: "item" as const, spans: parseSpans(item[1]) };
    return raw.trim()
      ? { kind: "text" as const, spans: parseSpans(raw) }
      : { kind: "gap" as const, spans: [] };
  }),
);
</script>

<template>
  <div class="notes text-[12px] leading-6 text-secondary">
    <template v-for="(line, index) in lines" :key="index">
      <h3 v-if="line.kind === 'heading'" class="mt-3 text-[13px] font-semibold text-ivory">
        <template v-for="(s, i) in line.spans" :key="i">
          <code v-if="s.kind === 'code'" class="rounded bg-elevated px-1 py-0.5 font-mono text-[11px] text-gold-soft">{{ s.text }}</code>
          <a v-else-if="s.kind === 'link' && s.href" class="cursor-pointer text-gold-soft underline decoration-gold/40 hover:text-ivory" @click.prevent="openLink(s.href)">{{ s.text }}</a>
          <template v-else>{{ s.text }}</template>
        </template>
      </h3>
      <p v-else-if="line.kind === 'item'" class="flex gap-2">
        <span class="text-gold">•</span>
        <span>
          <template v-for="(s, i) in line.spans" :key="i">
            <strong v-if="s.kind === 'bold'" class="font-semibold text-ivory">{{ s.text }}</strong>
            <code v-else-if="s.kind === 'code'" class="rounded bg-elevated px-1 py-0.5 font-mono text-[11px] text-gold-soft">{{ s.text }}</code>
            <a v-else-if="s.kind === 'link' && s.href" class="cursor-pointer text-gold-soft underline decoration-gold/40 hover:text-ivory" @click.prevent="openLink(s.href)">{{ s.text }}</a>
            <template v-else>{{ s.text }}</template>
          </template>
        </span>
      </p>
      <div v-else-if="line.kind === 'gap'" class="h-2" />
      <p v-else>
        <template v-for="(s, i) in line.spans" :key="i">
          <strong v-if="s.kind === 'bold'" class="font-semibold text-ivory">{{ s.text }}</strong>
          <code v-else-if="s.kind === 'code'" class="rounded bg-elevated px-1 py-0.5 font-mono text-[11px] text-gold-soft">{{ s.text }}</code>
          <a v-else-if="s.kind === 'link' && s.href" class="cursor-pointer text-gold-soft underline decoration-gold/40 hover:text-ivory" @click.prevent="openLink(s.href)">{{ s.text }}</a>
          <template v-else>{{ s.text }}</template>
        </template>
      </p>
    </template>
  </div>
</template>
