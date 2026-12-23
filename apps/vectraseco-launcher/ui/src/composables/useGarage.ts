import { computed, ref } from "vue";

export type Paint = "white" | "silver" | "black" | "red" | "blue" | "green";
export type Scenery = "sunset" | "night" | "dawn" | "auto";

/** Dark, middle and light tone of each paint. White is the car as it was drawn. */
export const PAINTS: Record<Paint, [string, string, string]> = {
  white: ["#ab94c6", "#d3c1e0", "#fff1e6"],
  silver: ["#6d6b86", "#a3a2b8", "#dcdbe6"],
  black: ["#201a30", "#3b3252", "#75698f"],
  red: ["#7d1238", "#c8203f", "#ff7a68"],
  blue: ["#1f3a8a", "#2f6fd0", "#8cc8ff"],
  green: ["#0f5b52", "#1f9a7c", "#8fe6b4"],
};
export const SCENERIES: Scenery[] = ["sunset", "night", "dawn", "auto"];

const STORE = "vectraseco.garage";

function read(): { paint: Paint; scenery: Scenery } {
  try {
    const kept = JSON.parse(localStorage.getItem(STORE) ?? "{}");
    return {
      paint: kept.paint in PAINTS ? kept.paint : "white",
      scenery: SCENERIES.includes(kept.scenery) ? kept.scenery : "sunset",
    };
  } catch {
    return { paint: "white", scenery: "sunset" };
  }
}

const kept = read();
export const paint = ref<Paint>(kept.paint);
export const scenery = ref<Scenery>(kept.scenery);

const hour = ref(new Date().getHours());
/** The scenery to draw: "auto" goes by this PC's clock. */
export const sceneNow = computed(() => {
  if (scenery.value !== "auto") return scenery.value;
  if (hour.value >= 5 && hour.value < 12) return "dawn";
  return hour.value >= 12 && hour.value < 19 ? "sunset" : "night";
});

export function setGarage(next: { paint?: Paint; scenery?: Scenery }) {
  paint.value = next.paint ?? paint.value;
  scenery.value = next.scenery ?? scenery.value;
  hour.value = new Date().getHours();
  localStorage.setItem(STORE, JSON.stringify({ paint: paint.value, scenery: scenery.value }));
}

function mix(from: string, to: string, part: number): string {
  const at = (color: string, i: number) => parseInt(color.slice(1 + i * 2, 3 + i * 2), 16);
  const one = (i: number) => Math.round(at(from, i) + (at(to, i) - at(from, i)) * part);
  return `#${[0, 1, 2].map((i) => one(i).toString(16).padStart(2, "0")).join("")}`;
}

/** A tone of the paint, from 0 (shadow) to 1 (light). */
export function tone(level: number): string {
  const [dark, middle, light] = PAINTS[paint.value];
  return level < 0.5 ? mix(dark, middle, level * 2) : mix(middle, light, level * 2 - 1);
}
