import type { HostInfo, LauncherConfig } from "./types";

export type Goal = "fps" | "balanced" | "beauty";
export const GOALS: Goal[] = ["fps", "balanced", "beauty"];

type GoalSettings = Pick<LauncherConfig, "profile" | "upscaler" | "upscaler_scale">;

/**
 * What each goal sets: the console profile and the picture's render size, the two that weigh most.
 * Frame generation and the FPS limit are a matter of taste and stay as they are.
 */
export function goalSettings(goal: Goal, host: HostInfo): GoalSettings {
  // The Series X profile alone wants about 6.2 GB.
  const small = host.vram_gb > 0 && host.vram_gb <= 8;
  if (goal === "fps") return { profile: "SeriesS", upscaler: "Auto", upscaler_scale: "Performance" };
  if (goal === "beauty") return { profile: "SeriesX", upscaler: "Auto", upscaler_scale: "Quality" };
  return { profile: small ? "SeriesS" : "SeriesX", upscaler: "Auto", upscaler_scale: "Balanced" };
}

/** The goal the settings are at now, or none when they were changed by hand. */
export function currentGoal(config: LauncherConfig, host: HostInfo): Goal | null {
  return (
    GOALS.find((goal) =>
      Object.entries(goalSettings(goal, host)).every(([key, value]) => config[key as keyof GoalSettings] === value),
    ) ?? null
  );
}
