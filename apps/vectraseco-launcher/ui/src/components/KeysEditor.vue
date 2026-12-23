<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { computed, onBeforeUnmount, ref } from "vue";
import { t, translateCode } from "../i18n";

/** Actions of controls.ini in the order shown. */
const actions = [
  "move_up", "move_down", "move_left", "move_right", "walk",
  "sprint", "jump", "reload", "crouch", "enter_vehicle", "interact",
  "weapon_wheel", "cover", "look_behind", "focus", "menu", "view",
  "shoot_key", "aim_key", "handbrake", "horn", "headlights", "radio_wheel",
  "dpad_up", "dpad_down", "dpad_left", "dpad_right",
];

const open = ref(false);
const entries = ref<Record<string, string>>({});
const changed = ref(false);
const capturing = ref("");
const adding = ref(false);
const message = ref("");
const resetAsked = ref(false);
const sensitivity = computed(() => entries.value.sensitivity ?? "1.0");

async function load() {
  try {
    entries.value = await invoke<Record<string, string>>("read_controls");
    changed.value = false;
  } catch (e) {
    message.value = translateCode(String(e));
  }
}

async function toggle() {
  stop();
  open.value = !open.value;
  if (open.value) await load();
}

async function save(next: Record<string, string>, done: string) {
  try {
    await invoke("save_controls", { entries: next });
    await load();
    message.value = done;
  } catch (e) {
    message.value = translateCode(String(e));
  }
}

function reset() {
  if (!resetAsked.value) {
    resetAsked.value = true;
    return;
  }
  resetAsked.value = false;
  void save({}, t("keys.saved"));
}

function set(key: string, value: string) {
  entries.value = { ...entries.value, [key]: value };
  changed.value = true;
}

/** The runtime's name for a key event's physical key, or "". */
function keyName(code: string): string {
  const named: Record<string, string> = {
    Space: "SPACE", ShiftLeft: "SHIFT", ShiftRight: "RSHIFT", ControlLeft: "CTRL", ControlRight: "RCTRL",
    AltLeft: "ALT", AltRight: "RALT", Tab: "TAB", Enter: "ENTER", Escape: "ESC", Backspace: "BACKSPACE",
    ArrowUp: "UP", ArrowDown: "DOWN", ArrowLeft: "LEFT", ArrowRight: "RIGHT", CapsLock: "CAPSLOCK",
    Insert: "INSERT", Delete: "DELETE", Home: "HOME", End: "END", PageUp: "PAGEUP", PageDown: "PAGEDOWN",
    NumpadAdd: "NUMADD", NumpadSubtract: "NUMSUBTRACT", NumpadMultiply: "NUMMULTIPLY",
    NumpadDivide: "NUMDIVIDE", NumpadDecimal: "NUMDECIMAL",
    Minus: "MINUS", Equal: "EQUALS", Comma: "COMMA", Period: "PERIOD", Slash: "SLASH",
  };
  const letter = /^(?:Key|Digit)([A-Z0-9])$/.exec(code);
  if (letter) return letter[1];
  const pad = /^Numpad([0-9])$/.exec(code);
  if (pad) return `NUM${pad[1]}`;
  if (/^F([1-9]|1[0-2])$/.test(code)) return code;
  return named[code] ?? "";
}

function take(name: string) {
  const key = capturing.value;
  const before = adding.value && entries.value[key] && entries.value[key] !== "none" ? `${entries.value[key]}, ` : "";
  set(key, before + name);
  stop();
}

function onKey(event: KeyboardEvent) {
  event.preventDefault();
  event.stopPropagation();
  const name = keyName(event.code);
  if (name) take(name);
}

function onMouse(event: MouseEvent) {
  event.preventDefault();
  event.stopPropagation();
  take(["MOUSE1", "MOUSE3", "MOUSE2", "MOUSE4", "MOUSE5"][event.button] ?? "MOUSE1");
}

function stop() {
  capturing.value = "";
  window.removeEventListener("keydown", onKey, true);
  window.removeEventListener("mousedown", onMouse, true);
  window.removeEventListener("blur", stop);
}

/** The next key or mouse button goes to `key`. */
function capture(key: string, add: boolean) {
  stop();
  capturing.value = key;
  adding.value = add;
  window.addEventListener("keydown", onKey, true);
  // After this click, or it would be taken as the button.
  setTimeout(() => window.addEventListener("mousedown", onMouse, true));
  window.addEventListener("blur", stop);
}

onBeforeUnmount(stop);
</script>

<template>
  <div class="oly-card mt-4 p-4">
    <button class="flex w-full items-center gap-2 text-left text-[13px] font-semibold text-ivory" :aria-expanded="open" @click="toggle">
      {{ t("keys.title") }}
      <span class="ml-auto text-muted">{{ open ? "−" : "+" }}</span>
    </button>
    <template v-if="open">
      <p class="mt-1 text-[13px] leading-5 text-muted">{{ t("keys.help") }}</p>
      <div class="mt-3 flex items-center gap-3 text-[13px] text-secondary">
        <label class="flex-1" for="sensitivity">{{ t("keys.sensitivity") }} · {{ sensitivity }}</label>
        <input
          id="sensitivity" type="range" min="0.1" max="3" step="0.01" :value="sensitivity"
          @input="set('sensitivity', ($event.target as HTMLInputElement).value)"
        />
      </div>
      <label v-for="flag in ['invert_y', 'wheel_invert']" :key="flag" class="mt-2 flex items-center gap-3 text-[13px] text-secondary">
        <span class="flex-1">{{ t(`keys.${flag}`) }}</span>
        <input type="checkbox" :checked="entries[flag] === '1'" @change="set(flag, ($event.target as HTMLInputElement).checked ? '1' : '0')" />
      </label>
      <div v-for="action in actions" :key="action" class="mt-1 flex items-center gap-2 text-[13px] text-secondary">
        <span class="min-w-0 flex-1 truncate">{{ t(`bind.${action}`) }}</span>
        <button class="oly-btn min-w-32 justify-center" :class="{ '!border-gold !text-gold': capturing === action }" @click="capture(action, false)">
          {{ capturing === action ? t("keys.press") : entries[action] || "—" }}
        </button>
        <button class="oly-btn" :title="t('keys.add')" :aria-label="t('keys.add')" @click="capture(action, true)">+</button>
        <button class="oly-btn" :title="t('keys.clear')" :aria-label="t('keys.clear')" @click="set(action, 'none')">×</button>
      </div>
      <div class="mt-3 flex flex-wrap items-center gap-2">
        <button class="oly-btn" :disabled="!changed" @click="save(entries, t('keys.saved'))">{{ t("advanced.userEnvSave") }}</button>
        <button class="oly-btn ml-auto" @click="reset" @blur="resetAsked = false">
          {{ resetAsked ? t("profiles.resetConfirm") : t("keys.reset") }}
        </button>
      </div>
      <p v-if="message" class="mt-2 text-[13px] text-muted">{{ message }}</p>
    </template>
  </div>
</template>
