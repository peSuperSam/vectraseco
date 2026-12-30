import { emit } from "@tauri-apps/api/event";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { BenchmarkRow, InitState, LauncherConfig, Release, SupportInfo, UpdateEvent } from "../types";

/**
 * The launcher in a plain browser, for looking at the screens: `npm run dev`, then
 * http://localhost:1420/. Every value is made up. `main.ts` loads this file only in
 * development and outside Tauri, so the built launcher does not have it.
 *
 * `?lang=` picks the language and `?scene=` a situation: `cold`, `update`, `notices`, `no-folder`, `tour`, `crash`, `nvidia`.
 */
const query = new URLSearchParams(location.search);
const scene = query.get("scene") ?? "";
const LINK = "https://example.com";
const MB = 1024 * 1024;

const defaults: LauncherConfig = {
  profile: "SeriesX", display_mode: "Borderless", fps_cap: "Unset", skip_intro: true, dred: false,
  d3d12_debug: false, shader_opt_639: true, trainer: true, prompts: "Auto", ds_triggers: true,
  post_launch: "KeepOpen", stream_budget_mb: null, onboarding_seen: scene !== "tour", language: query.get("lang") ?? "pt-BR",
  upscaler: "Auto", upscaler_scale: "Auto", frame_generator: "Auto", frame_generation: "Auto",
  fsr_fg_version: "Default", anti_lag: "Auto",
};

const state: InitState = {
  root: "C:\\Exemplo\\VectraSeco",
  root_name: "VectraSeco",
  config: { ...defaults },
  game_dir: "D:\\Exemplo\\Jogo",
  game_name: "Jogo",
  game_ready: true,
  runtime_ready: true,
  play_block_reason: null,
  cache_bytes: 2300 * MB,
  cache_error: null,
  version: "0.0.0",
  github_url: LINK, github_org_url: LINK, kofi_url: LINK, docs_url: LINK,
  updates_enabled: true,
  status: "",
  status_detail: "",
  on_onedrive: false,
  playing: false,
  user_env: false,
  host: {
    os: "Windows 11", cpu: "Processador de exemplo", gpu: "Placa de exemplo", ram_gb: 32, vram_gb: 12,
    is_amd: true, is_nvidia: false,
  },
};
if (scene === "notices") {
  state.on_onedrive = true;
  state.host.vram_gb = 8;
  state.config.d3d12_debug = true;
}
if (scene === "nvidia") Object.assign(state.host, { is_amd: false, is_nvidia: true });
if (scene === "no-folder") {
  Object.assign(state, { game_dir: null, game_name: null, game_ready: false, play_block_reason: "missing_game_dir" });
}

const notes = "## Novidades\n\n- Uma melhoria de exemplo.\n- Outra melhoria de exemplo.\n\n## Correções\n\n- Um erro de exemplo.";
const release = (tag: string, date: string, extra: Partial<Release> = {}): Release => ({
  tag, date, notes, prerelease: false, installable: true, is_newer: false, is_current: false, ...extra,
});
const releases: Release[] = [
  ...(scene === "update" || scene === "notices" ? [release("v0.0.1", "2026-02-01T12:00:00Z", { is_newer: true })] : []),
  release("v0.0.0", "2026-01-15T12:00:00Z", { is_current: true }),
  release("v0.0.0-beta", "2026-01-01T12:00:00Z", { prerelease: true }),
];

const run = (time_utc: string, fps: number, name: string, upscaler: string): BenchmarkRow => ({
  time_utc, name, seconds: 60, frames: fps * 60, average_fps: fps, low_1_fps: fps * 0.72, low_01_fps: fps * 0.6,
  least_fps: fps * 0.5, most_fps: fps * 1.3, median_ms: 1000 / fps, p99_ms: 1390 / fps, route: "all",
  settings: [["resolution", "1920x1080"], ["upscaler", upscaler], ["frame_generation", "off"]],
  curve: Array.from({ length: 60 }, (_, i) => fps + 5 * Math.sin(i / 4) + 2 * Math.sin(i * 1.7)),
});
let benches = [run("2026-01-20T20:00:00Z", 48, "Depois", "fsr"), run("2026-01-19T20:00:00Z", 44, "Antes", "off")];

const file = (name: string, megabytes: number, hoursAgo = 1) => ({
  name, bytes: megabytes * MB, modified: Math.round(Date.now() / 1000) - hoursAgo * 3600,
});
const support: SupportInfo = {
  logs: [file("vectraseco-play-20260120-200000.log", 1.4), file("vectraseco-play-20260119-200000.log", 0.9)],
  backups: [
    file("auto-20260120-200000.zip", 3.1), file("antes-20260120-180000.zip", 3.1, 2), file("auto-20260119-200000.zip", 3, 24),
    file("saves-20260119-180000.zip", 3, 26), ...[3, 4, 5, 6].map((day) => file(`auto-2026011${9 - day}-200000.zip`, 3, day * 24)),
  ],
  old_bytes: 420 * MB,
  legacy_images_bytes: scene === "notices" ? 300 * MB : 0,
  checks: ["runtime", "shaders", "agility", "fsr", "dlss"].map((id) => ({ id, ok: id !== "dlss" })),
};

let playing = false;
let nvApplied = false;
let started = 1_768_939_200;
let exitCode = 0;
let background: string | null = null;
let userEnv = "# Linha de exemplo\n";
let controls: Record<string, string> = { move_up: "W", move_down: "S", move_left: "A", move_right: "D", sensitivity: "1.0" };
let profiles = ["Exemplo"];
let preparing: number | undefined;

function send(event: string, payload: unknown) {
  void emit(event, payload);
}

function finishPreparing(ok: boolean, message: string) {
  window.clearInterval(preparing);
  preparing = undefined;
  send("prepare-done", { ok, message });
}

function endGame(code: number) {
  playing = false;
  exitCode = code;
  send("game-exited", { exit_code: code });
}

type Args = Record<string, unknown>;
/** What each command of `src/commands.rs` answers here. One not listed answers nothing. */
const commands: Record<string, (args: Args) => unknown> = {
  init_state: () => state,
  save_config: ({ config }) => void (state.config = config as LauncherConfig),
  reset_config: () => void (state.config = { ...defaults, onboarding_seen: true }),
  game_status: () => playing,
  last_session: () => ({
    started, seconds: playing ? null : 2700, exit_code: playing ? null : exitCode, safe: false, estimated: false,
    avg_fps: 48.2, worst_hitch_ms: 90, peak_commit_mb: 12_000, commit_limit_mb: 32_000, cache_warm: scene !== "cold" && scene !== "notices",
    nvidia_heap_low: scene === "notices",
  }),
  launch_game: () => {
    playing = true;
    started = Math.floor(Date.now() / 1000);
    window.setTimeout(() => endGame(0), 8000);
    return { warning: scene === "notices" ? "auto_backup_failed" : null, post_launch: state.config.post_launch };
  },
  pick_game_dir: () => {
    Object.assign(state, { game_dir: "D:\\Exemplo\\Jogo", game_name: "Jogo", game_ready: true, play_block_reason: null });
    return state;
  },
  check_updates: () => {
    const event: UpdateEvent = { kind: "releases", releases, offline: false, reserve: false };
    send("update-event", event);
  },
  install_release: () => {
    const step = (at: number, progress: string, percent: number | null) =>
      window.setTimeout(() => send("update-event", { kind: "downloading", progress, percent }), at);
    for (let percent = 0; percent <= 100; percent += 5) step(percent * 40, "downloading_update", percent);
    step(4500, "verifying_update", null);
    step(5500, "extracting_update", null);
    window.setTimeout(() => send("update-event", { kind: "installed", restart_needed: true }), 6500);
  },
  read_update_source: () => null,
  prepare_shaders: () => {
    const total = 4000;
    let done = 0;
    preparing = window.setInterval(() => {
      done = Math.min(total, done + 80);
      send("prepare-progress", { done, total });
      if (done === total) finishPreparing(true, `${total}/${total}`);
    }, 200);
  },
  stop_prepare_shaders: () => finishPreparing(false, "prepare_canceled"),
  clear_cache: () => {
    const freed_bytes = state.cache_bytes;
    state.cache_bytes = 0;
    return { freed_bytes, cache_bytes: 0 };
  },
  get_benchmarks: () => benches,
  delete_benchmark: ({ time }) => void (benches = benches.filter((row) => row.time_utc !== time)),
  rename_benchmark: ({ time, name }) => {
    benches = benches.map((row) => (row.time_utc === time ? { ...row, name: String(name) } : row));
  },
  support_info: () => support,
  backup_saves: () => void support.backups.unshift(file("saves-exemplo.zip", 3)),
  delete_backup: ({ name }) => void (support.backups = support.backups.filter((item) => item.name !== name)),
  clean_old_versions: () => void (support.old_bytes = 0),
  clean_legacy_images: () => {
    const freed = support.legacy_images_bytes;
    support.legacy_images_bytes = 0;
    return freed;
  },
  check_nv_profile: () => (nvApplied ? "enough" : "low"),
  apply_nv_profile: () => {
    if (state.host.is_amd) throw "nv_profile_refused";
    nvApplied = true;
  },
  open_log: () => {
    if (scene === "notices") throw "no_log";
  },
  zip_logs: () => "vectraseco-logs-exemplo.zip",
  draft_report: () => {
    if (scene === "no-folder") throw "missing_runtime";
    return [
      { name: "logs/vectraseco-play-20260120-200000.log", bytes: 1.4 * MB, on: true },
      { name: "logs/vectraseco-play-20260119-200000.log", bytes: 0.9 * MB, on: true },
      { name: "logs/vectraseco-prepare-20260118-200000.log", bytes: 40_000, on: false },
      { name: "data/7952987A/crashes.log", bytes: 3000, on: true },
      { name: "options.ini", bytes: 900, on: true },
      { name: "launcher/vectraseco-launcher.json", bytes: 700, on: true },
      { name: "launcher/pc.txt", bytes: 120, on: true },
      { name: "launcher/user.env", bytes: 20, on: false },
    ];
  },
  make_report: () => ({ name: "vectraseco-relato-20260120-210000.zip", bytes: 0.4 * MB }),
  install_dlss: () => void support.checks.forEach((check) => (check.ok = true)),
  import_dlss: () => false,
  recommend: () => "Recomendação de exemplo: Series X, upscaler em Quality.",
  read_background: () => background,
  pick_background: () => {
    const svg = "<svg xmlns='http://www.w3.org/2000/svg' width='160' height='90'><rect width='160' height='90' fill='#2b6f8f'/></svg>";
    return (background = `data:image/svg+xml,${encodeURIComponent(svg)}`);
  },
  clear_background: () => void (background = null),
  read_user_env: () => userEnv,
  save_user_env: ({ text }) => {
    userEnv = String(text);
    return [];
  },
  read_controls: () => controls,
  save_controls: ({ entries }) => void (controls = entries as Record<string, string>),
  list_profiles: () => profiles,
  save_profile: ({ name }) => void (profiles = [...new Set([...profiles, String(name)])]),
  delete_profile: ({ name }) => void (profiles = profiles.filter((item) => item !== name)),
};

export function installPreview() {
  mockWindows("main");
  mockIPC(
    (command, args) => {
      const answer = commands[command]?.((args ?? {}) as Args);
      // A copy, as over the real bridge: the window must not share objects with this file.
      return answer === undefined ? undefined : JSON.parse(JSON.stringify(answer));
    },
    { shouldMockEvents: true },
  );
  // 0x887A0006: the card was lost.
  if (scene === "crash") window.setTimeout(() => endGame(-2005270522), 1500);
}
