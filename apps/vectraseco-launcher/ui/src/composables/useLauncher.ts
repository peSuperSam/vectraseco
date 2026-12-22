import { computed, inject, onMounted, onUnmounted, ref, watch, type InjectionKey } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { setLanguagePreference, t, translateCode } from "../i18n";
import {
  exitCodeHex,
  formatBytes,
  type BenchmarkRow,
  type CacheReport,
  type GameExited,
  type GamePick,
  type InitState,
  type LaunchOutcome,
  type LauncherConfig,
  type PrepareDone,
  type PrepareProgress,
  type Release,
  type SupportInfo,
  type Section,
  type UpdateEvent,
} from "../types";

// DEVICE_REMOVED (how the runtime ends when the card is lost) and DEVICE_HUNG.
const DXGI_DEVICE_LOST = [0x887a0005, 0x887a0006];
const STATUS_BREAKPOINT = 0x80000003;
/** The version last played, kept by the window: the first opening of a new one is slow. */
const PLAYED_VERSION = "vectraseco.playedVersion";

export function useLauncher() {
  const state = ref<InitState | null>(null);
  const splash = ref(true);
  /** Why the first read of the state failed; the splash shows it. */
  const startError = ref("");
  const playing = ref(false);
  const launching = ref(false);
  const confirmCache = ref(false);
  const busy = ref(false);
  const clearing = ref(false);
  const tour = ref(false);
  const section = ref<Section>("home");
  const updateCode = ref("offline");
  const updateTag = ref("");
  const releases = ref<Release[]>([]);
  const releasesOffline = ref(false);
  const updateError = ref("");
  const support = ref<SupportInfo | null>(null);
  const advice = ref("");
  const advising = ref(false);
  const installingDlss = ref(false);
  const crash = ref<GameExited | null>(null);
  const benches = ref<BenchmarkRow[]>([]);
  const streamCustom = ref("");
  const prewarming = ref(false);
  const prewarmDone = ref(0);
  const prewarmTotal = ref(0);
  const playedVersion = ref(localStorage.getItem(PLAYED_VERSION));
  let unlistenUpdate: UnlistenFn | null = null;
  let unlistenExit: UnlistenFn | null = null;
  let unlistenPrepareProgress: UnlistenFn | null = null;
  let unlistenPrepareDone: UnlistenFn | null = null;

  const config = computed(() => state.value?.config ?? null);
  const showDlss = computed(() => !state.value?.host.is_amd);
  const showAntiLag = computed(() => !!state.value?.host.is_amd);
  const canPlay = computed(
    () =>
      state.value != null
      && state.value.play_block_reason == null
      && !launching.value
      && !playing.value
      && !prewarming.value
      && !clearing.value,
  );

  const canPrewarm = computed(
    () =>
      state.value != null
      && state.value.play_block_reason == null
      && !playing.value
      && !prewarming.value
      && !busy.value
      && !launching.value,
  );

  /** True until the first game of this version has ended, so the notice stays up while it opens. */
  const firstOpen = computed(() => state.value != null && playedVersion.value !== state.value.version);

  const updateLabel = computed(() => {
    if (updateCode.value === "tag") return updateTag.value;
    return t(`update.${updateCode.value}`);
  });

  const splashLines = computed(() => {
    const current = state.value;
    if (!current) {
      return [
        { label: t("splash.installFolder"), ok: false },
        { label: t("splash.runtime"), ok: false },
        { label: t("splash.gameExe"), ok: false },
        { label: t("splash.hardware"), ok: false },
      ];
    }
    return [
      { label: current.root_name, ok: true },
      { label: t("splash.runtime"), ok: current.runtime_ready },
      { label: t("splash.gameExe"), ok: current.game_ready },
      { label: current.host.gpu || t("splash.hardware"), ok: current.host.ram_gb > 0 },
    ];
  });

  const sections = computed(() =>
    (["home", "settings", "versions", "performance", "support"] as const).map((id) => ({
      id,
      label: t(`nav.${id}`),
    })),
  );

  const newRelease = computed(
    () => releases.value.find((item) => item.is_newer && item.installable && !item.prerelease) ?? null,
  );

  const installing = computed(() =>
    ["downloading_update", "verifying_update", "extracting_update"].includes(updateCode.value),
  );

  const statusText = computed(() => {
    if (!state.value) return "";
    const code = state.value.status;
    if (!code) return "";
    return translateCode(code, { detail: state.value.status_detail });
  });

  const crashHint = computed(() => {
    if (!crash.value) return "";
    const unsigned = crash.value.exit_code >>> 0;
    if (DXGI_DEVICE_LOST.includes(unsigned)) return t("crash.deviceHung");
    if (unsigned === STATUS_BREAKPOINT) return t("crash.breakpoint");
    return "";
  });

  const streamIsCustom = computed(() => {
    const value = config.value?.stream_budget_mb;
    return value != null && value !== 3000 && value !== 4000;
  });

  watch(
    () => state.value?.config.language,
    (language) => {
      if (language) setLanguagePreference(language);
    },
  );

  watch(playing, (active) => {
    if (!active) playedVersion.value = localStorage.getItem(PLAYED_VERSION);
  });

  function setStatus(code: string, detail = "") {
    if (!state.value) return;
    state.value.status = code;
    state.value.status_detail = detail;
  }

  function reportFailure(error: unknown) {
    console.warn(error);
    setStatus("action_failed", translateCode(String(error)));
  }

  async function persist() {
    if (!state.value) return;
    try {
      await invoke("save_config", { config: state.value.config });
    } catch (error) {
      reportFailure(error);
    }
  }

  async function choose<T extends keyof LauncherConfig>(key: T, value: LauncherConfig[T]) {
    if (!state.value) return;
    state.value.config[key] = value;
    await persist();
  }

  async function chooseLanguage(value: string) {
    setLanguagePreference(value);
    await choose("language", value);
  }

  async function chooseStream(value: number | null) {
    if (value != null) streamCustom.value = String(value);
    await choose("stream_budget_mb", value);
  }

  async function applyCustomStream() {
    const parsed = Number.parseInt(streamCustom.value, 10);
    if (!Number.isFinite(parsed) || parsed <= 0) return;
    await choose("stream_budget_mb", parsed);
  }

  function applyPick(pick: GamePick) {
    if (!state.value) return;
    state.value.game_dir = pick.game_dir;
    state.value.game_name = pick.game_name;
    state.value.game_ready = pick.game_ready;
    state.value.on_onedrive = pick.on_onedrive;
    state.value.play_block_reason = pick.play_block_reason;
  }

  function applyUpdate(event: UpdateEvent) {
    if (!state.value) return;
    if (event.kind === "checking") updateCode.value = "checking";
    if (event.kind === "releases") {
      releases.value = event.releases;
      releasesOffline.value = event.offline;
      updateError.value = "";
      const newer = event.releases.find((item) => item.is_newer && !item.prerelease);
      updateTag.value = newer?.tag ?? "";
      updateCode.value = newer ? "tag" : event.offline ? "offline" : "updated";
    }
    if (event.kind === "downloading") updateCode.value = event.progress;
    if (event.kind === "installed") {
      updateCode.value = event.restart_needed ? "restart" : "updated";
    }
    if (event.kind === "error") {
      updateCode.value = "failed";
      updateError.value = translateCode(event.message);
    }
  }

  async function loadSupport() {
    try {
      support.value = await invoke<SupportInfo>("support_info");
    } catch (error) {
      support.value = null;
      reportFailure(error);
    }
  }

  async function loadBenchmarks() {
    try {
      benches.value = await invoke<BenchmarkRow[]>("get_benchmarks");
    } catch (error) {
      benches.value = [];
      reportFailure(error);
    }
  }

  watch(section, (id) => {
    if (id === "performance") void loadBenchmarks();
    if (id === "support") void loadSupport();
  });

  let statusTimer: ReturnType<typeof setInterval> | null = null;

  onMounted(async () => {
    unlistenUpdate = await listen<UpdateEvent>("update-event", (payload) => applyUpdate(payload.payload));
    unlistenPrepareProgress = await listen<PrepareProgress>("prepare-progress", (payload) => {
      prewarming.value = true;
      prewarmDone.value = payload.payload.done;
      prewarmTotal.value = payload.payload.total;
    });
    unlistenPrepareDone = await listen<PrepareDone>("prepare-done", async (payload) => {
      prewarming.value = false;
      if (state.value) {
        try {
          const next = await invoke<InitState>("init_state");
          state.value.cache_bytes = next.cache_bytes;
          state.value.cache_error = next.cache_error;
        } catch (error) {
          // The last known cache size stays; the prewarm result is what to show.
          console.warn(error);
        }
      }
      const code = payload.payload.message;
      if (!payload.payload.ok && code === "prepare_canceled") {
        setStatus("prepare_canceled");
      } else if (!payload.payload.ok && (code === "no_shaders" || code === "no_prepare_summary")) {
        setStatus(code);
      } else {
        setStatus(payload.payload.ok ? "prewarm_done" : "prewarm_failed", code);
      }
    });
    unlistenExit = await listen<GameExited>("game-exited", async (payload) => {
      playing.value = false;
      if (payload.payload.exit_code === 0) {
        crash.value = null;
        return;
      }
      crash.value = payload.payload;
      section.value = "support";
      const window = getCurrentWindow();
      await window.unminimize();
      await window.setFocus();
    });
    await start();
  });

  /** Reads the state; run again by the splash's "try again". */
  async function start() {
    startError.value = "";
    try {
      state.value = await invoke<InitState>("init_state");
    } catch (error) {
      startError.value = translateCode(String(error));
      return;
    }
    setLanguagePreference(state.value.config.language);
    playing.value = state.value.playing;
    if (state.value.config.stream_budget_mb != null) {
      streamCustom.value = String(state.value.config.stream_budget_mb);
    }
    updateCode.value = state.value.updates_enabled ? "checking" : "offline";
    await checkUpdates();
    await loadBenchmarks();
    statusTimer ??= setInterval(async () => {
      try {
        playing.value = await invoke<boolean>("game_status");
      } catch (error) {
        console.warn(error);
      }
    }, 2000);
  }

  onUnmounted(() => {
    if (unlistenUpdate) unlistenUpdate();
    if (unlistenExit) unlistenExit();
    if (unlistenPrepareProgress) unlistenPrepareProgress();
    if (unlistenPrepareDone) unlistenPrepareDone();
    if (statusTimer) clearInterval(statusTimer);
  });

  function afterSplash() {
    splash.value = false;
    if (state.value && !state.value.config.onboarding_seen) tour.value = true;
  }

  async function finishTour() {
    tour.value = false;
    if (!state.value) return;
    state.value.config.onboarding_seen = true;
    await persist();
  }

  async function pickFolder() {
    try {
      const pick = await invoke<GamePick | null>("pick_game_dir");
      if (pick) applyPick(pick);
    } catch (error) {
      reportFailure(error);
    }
  }

  async function play(safe = false) {
    if (!canPlay.value || !state.value) return;
    launching.value = true;
    crash.value = null;
    try {
      const outcome = await invoke<LaunchOutcome>("launch_game", { safe });
      playing.value = true;
      localStorage.setItem(PLAYED_VERSION, state.value.version);
      if (outcome.warning) setStatus(outcome.warning);
      const window = getCurrentWindow();
      if (outcome.post_launch === "Minimize") await window.minimize();
      if (outcome.post_launch === "Close") await window.close();
    } catch (error) {
      setStatus(String(error));
    } finally {
      launching.value = false;
    }
  }

  async function clearCache() {
    if (!state.value) return;
    confirmCache.value = false;
    busy.value = true;
    clearing.value = true;
    setStatus("cache_clearing");
    try {
      const report = await invoke<CacheReport>("clear_cache");
      state.value.cache_bytes = report.cache_bytes;
      state.value.cache_error = null;
      setStatus("cache_cleared", formatBytes(report.freed_bytes));
    } catch (error) {
      setStatus(String(error));
    } finally {
      busy.value = false;
      clearing.value = false;
    }
  }

  async function openPath(target: "folder" | "log" | "user_env") {
    if (!state.value) return;
    try {
      await invoke("open_paths", { target });
      if (target === "folder") setStatus("folder_opened");
      else if (target === "log") setStatus("log_opened");
    } catch (error) {
      setStatus(String(error));
    }
  }

  async function zipLogs() {
    if (!state.value) return;
    busy.value = true;
    try {
      await invoke<string>("zip_logs");
      setStatus("zip_logs_done");
    } catch (error) {
      setStatus(String(error));
    } finally {
      busy.value = false;
    }
  }

  async function prewarm() {
    if (!canPrewarm.value) return;
    prewarming.value = true;
    prewarmDone.value = 0;
    prewarmTotal.value = 0;
    try {
      await invoke("prepare_shaders");
      setStatus("prewarm_started");
    } catch (error) {
      prewarming.value = false;
      setStatus(String(error));
    }
  }

  async function stopPrewarm() {
    if (!prewarming.value) return;
    try {
      await invoke("stop_prepare_shaders");
    } catch (error) {
      setStatus(String(error));
    }
  }

  /** Reads the settings again after a profile or a reset rewrote them. */
  async function reloadState() {
    try {
      state.value = await invoke<NonNullable<typeof state.value>>("init_state");
    } catch (error) {
      reportFailure(error);
      return;
    }
    const budget = state.value.config.stream_budget_mb;
    streamCustom.value = budget != null ? String(budget) : "";
  }

  async function restoreBackup(name: string) {
    busy.value = true;
    try {
      await invoke("restore_backup", { name });
      setStatus(t("status.restored"));
    } catch (error) {
      setStatus(String(error));
    } finally {
      busy.value = false;
    }
    await loadSupport();
  }

  async function cleanOldVersions() {
    try {
      await invoke("clean_old_versions");
    } catch (error) {
      setStatus(String(error));
    }
    await loadSupport();
  }

  async function deleteBackup(name: string) {
    try {
      await invoke("delete_backup", { name });
    } catch (error) {
      setStatus(String(error));
    }
    await loadSupport();
  }

  async function backupSaves() {
    if (!state.value) return;
    busy.value = true;
    try {
      await invoke<string>("backup_saves");
      setStatus("saves_backed_up");
      await loadSupport();
    } catch (error) {
      setStatus(String(error));
    } finally {
      busy.value = false;
    }
  }

  async function install(tag: string) {
    if (installing.value) return;
    updateError.value = "";
    try {
      await invoke("install_release", { tag });
    } catch (error) {
      updateError.value = translateCode(String(error));
    }
  }

  async function checkUpdates() {
    if (!state.value?.updates_enabled) return;
    try {
      await invoke("check_updates");
    } catch (error) {
      updateCode.value = "offline";
      reportFailure(error);
    }
  }

  async function recommend(apply: boolean) {
    advising.value = true;
    try {
      advice.value = await invoke<string>("recommend", { apply });
    } catch (error) {
      advice.value = translateCode(String(error));
    } finally {
      advising.value = false;
    }
  }

  async function installDlss() {
    if (installingDlss.value || playing.value) return;
    installingDlss.value = true;
    try {
      await invoke("install_dlss");
      setStatus("dlss_installed");
      support.value = await invoke<SupportInfo>("support_info");
    } catch (error) {
      setStatus(String(error));
    } finally {
      installingDlss.value = false;
    }
  }

  async function openLink(kind: "kofi" | "github" | "github_org" | "docs" | "fluxer") {
    if (!state.value) return;
    try {
      await invoke("open_link", { kind });
    } catch (error) {
      setStatus(String(error));
    }
  }

  return {
    state,
    splash,
    startError,
    start,
    reportFailure,
    playing,
    launching,
    confirmCache,
    busy,
    clearing,
    tour,
    section,
    updateCode,
    updateTag,
    releases,
    releasesOffline,
    updateError,
    newRelease,
    installing,
    support,
    advice,
    advising,
    installingDlss,
    installDlss,
    checkUpdates,
    recommend,
    crash,
    benches,
    streamCustom,
    prewarming,
    prewarmDone,
    prewarmTotal,
    config,
    showDlss,
    showAntiLag,
    canPlay,
    canPrewarm,
    firstOpen,
    updateLabel,
    splashLines,
    sections,
    statusText,
    crashHint,
    streamIsCustom,
    persist,
    choose,
    chooseLanguage,
    chooseStream,
    applyCustomStream,
    loadBenchmarks,
    afterSplash,
    finishTour,
    pickFolder,
    play,
    clearCache,
    openPath,
    zipLogs,
    prewarm,
    stopPrewarm,
    backupSaves,
    deleteBackup,
    restoreBackup,
    reloadState,
    cleanOldVersions,
    install,
    openLink,
  };
}

export const launcherKey: InjectionKey<ReturnType<typeof useLauncher>> = Symbol("launcher");

export function injectLauncher() {
  const launcher = inject(launcherKey);
  if (!launcher) throw new Error("launcher context is not provided");
  return launcher;
}
