export interface LauncherConfig {
  profile: "SeriesX" | "SeriesS";
  display_mode: "Borderless" | "Windowed";
  fps_cap: "Unset" | "Fps30" | "Fps40" | "Fps60";
  skip_intro: boolean;
  dred: boolean;
  d3d12_debug: boolean;
  shader_opt_639: boolean;
  trainer: boolean;
  prompts: "Auto" | "Keys" | "Xbox" | "PlayStation";
  ds_triggers: boolean;
  post_launch: "Minimize" | "Close" | "KeepOpen";
  stream_budget_mb: number | null;
  onboarding_seen: boolean;
  language: string;
  upscaler: "Auto" | "Off" | "Fsr" | "Dlss";
  upscaler_scale: "Auto" | "Native" | "UltraQuality" | "Quality" | "Balanced" | "Performance";
  frame_generator: "Auto" | "Off" | "Fsr" | "Dlss" | "Mvfg";
  frame_generation: "Auto" | "Off" | "X2" | "X3" | "X4";
  fsr_fg_version: "Default" | "3.1" | "4.0";
  anti_lag: "Auto" | "On" | "Off";
}

export interface HostInfo {
  os: string;
  cpu: string;
  gpu: string;
  ram_gb: number;
  vram_gb: number;
  is_amd: boolean;
  is_nvidia: boolean;
}

export interface InitState {
  root: string;
  root_name: string;
  config: LauncherConfig;
  game_dir: string | null;
  game_name: string | null;
  game_ready: boolean;
  runtime_ready: boolean;
  play_block_reason: string | null;
  cache_bytes: number;
  cache_error: string | null;
  version: string;
  github_url: string | null;
  github_org_url: string | null;
  kofi_url: string | null;
  docs_url: string | null;
  fluxer_url: string | null;
  updates_enabled: boolean;
  status: string;
  status_detail: string;
  on_onedrive: boolean;
  playing: boolean;
  user_env: boolean;
  host: HostInfo;
}

export interface GamePick {
  game_dir: string;
  game_name: string;
  game_ready: boolean;
  on_onedrive: boolean;
  play_block_reason: string | null;
}

export interface LaunchOutcome {
  warning: string | null;
  post_launch: LauncherConfig["post_launch"];
}

/** `last-session.json`, with what its log showed. */
export interface Session {
  started: number;
  seconds: number | null;
  exit_code: number | null;
  safe: boolean;
  estimated: boolean;
  avg_fps?: number | null;
  worst_hitch_ms?: number | null;
  peak_commit_mb?: number | null;
  commit_limit_mb?: number | null;
  cache_warm?: boolean;
  nvidia_heap_low?: boolean;
  build_dev?: boolean;
}

export interface CacheReport {
  freed_bytes: number;
  cache_bytes: number;
}

export interface BenchmarkRow {
  time_utc: string;
  seconds: number;
  frames: number;
  average_fps: number;
  low_1_fps: number;
  low_01_fps: number;
  least_fps: number;
  most_fps: number;
  median_ms: number;
  p99_ms: number;
  route: string;
  settings: [string, string][];
  curve: number[];
  name: string;
}

export interface Release {
  tag: string;
  date: string;
  notes: string;
  prerelease: boolean;
  installable: boolean;
  is_newer: boolean;
  is_current: boolean;
}

export interface FileEntry {
  name: string;
  bytes: number;
  modified: number;
}

export interface SupportInfo {
  logs: FileEntry[];
  backups: FileEntry[];
  old_bytes: number;
  legacy_images_bytes: number;
  checks: { id: string; ok: boolean }[];
}

/** What a report is about; `idea` carries no files. */
export type ReportKind = "wont_open" | "crash" | "slow" | "picture" | "other" | "idea";
/** What the Support guide starts from. */
export type Trouble = "wont_open" | "crash" | "slow" | "picture";

export interface ReportFile {
  name: string;
  bytes: number;
  on: boolean;
}

export interface Report {
  name: string;
  bytes: number;
}

export interface GameExited {
  exit_code: number;
}

export interface PrepareProgress {
  done: number;
  total: number;
}

export interface PrepareDone {
  ok: boolean;
  message: string;
}

export type UpdateEvent =
  | { kind: "checking" }
  | { kind: "releases"; releases: Release[]; offline: boolean; reserve: boolean }
  | { kind: "downloading"; progress: string; percent: number | null }
  | { kind: "installed"; restart_needed: boolean }
  | { kind: "error"; message: string };

export type Section = "home" | "settings" | "versions" | "performance" | "support";

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function exitCodeHex(code: number): string {
  return (code >>> 0).toString(16).toUpperCase().padStart(8, "0");
}
