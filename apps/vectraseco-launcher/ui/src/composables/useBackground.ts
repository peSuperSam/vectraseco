import { invoke } from "@tauri-apps/api/core";
import { ref } from "vue";

/** The user's picture behind the window, as a data URL. */
export const background = ref<string | null>(null);

export async function loadBackground() {
  try {
    background.value = await invoke<string | null>("read_background");
  } catch (error) {
    // A lost picture only leaves the plain background.
    console.warn(error);
    background.value = null;
  }
}

export async function pickBackground() {
  background.value = await invoke<string | null>("pick_background");
}

export async function clearBackground() {
  await invoke("clear_background");
  background.value = null;
}
