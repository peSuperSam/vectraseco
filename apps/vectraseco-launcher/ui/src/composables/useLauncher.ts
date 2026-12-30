import { computed, inject, onMounted, onUnmounted, ref, watch, type InjectionKey } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { setLanguagePreference, t, translateCode } from "../i18n";
import { goalSettings, type Goal } from "../goals";
import { useNotices, type Situation } from "./useNotices";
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
  type ReportKind,
  type Session,
  type SupportInfo,
  type Section,
  type Trouble,
  type UpdateEvent,
} from "../types";

// DEVICE_REMOVED (how the runtime ends when the card is lost) and DEVICE_HUNG.
const DXGI_DEVICE_LOST = [0x887a0005, 0x887a0006];
const STATUS_BREAKPOINT = 0x80000003;
/** The version last played, kept by the window: the first opening of a new one is slow. */
const SEEN_VERSION = "vectraseco.seen-version";
const PLAYED_VERSION = "vectraseco.playedVersion";
/** The session whose log asked for the NVIDIA profile when it was applied. */
const NV_FIXED = "vectraseco.nvFixed";
/** The player said no to the NVIDIA profile: Play does not ask again until it was seen in place. */
const NV_REFUSED = "vectraseco.nvRefused";

type PlayOptions = { safe?: boolean; detailed?: boolean };

export function useLauncher() {
  const state = ref<InitState | null>(null);
  const splash = ref(true);
  /** Why the first read of the state failed; the splash shows it. */
  const startError = ref("");
  const playing = ref(false);
  const launching = ref(false);
  const confirmCache = ref(false);
  /** The Play that waits for an answer about the NVIDIA profile. */
  const nvAsk = ref<PlayOptions | null>(null);
  const nvApplying = ref(false);
  const busy = ref(false);
  const clearing = ref(false);
  const tour = ref(false);
  const section = ref<Section>("home");
  const updateCode = ref("offline");
  const updateTag = ref("");
  const releases = ref<Release[]>([]);
  const releasesOffline = ref(false);
  /** The list came from the reserve address. */
  const releasesReserve = ref(false);
  /** Of the package, while it downloads. */
  const updatePercent = ref<number | null>(null);
  const updateError = ref("");
  const support = ref<SupportInfo | null>(null);
  const advice = ref("");
  const advising = ref(false);
  const installingDlss = ref(false);
  const crash = ref<GameExited | null>(null);
  /** The report window: `null` closed, `""` open and asking what it is about. */
  const reporting = ref<ReportKind | "" | null>(null);
  /** The problem open in the Support guide. */
  const trouble = ref<Trouble | "">("");
  const benches = ref<BenchmarkRow[]>([]);
  const streamCustom = ref("");
  const prewarming = ref(false);
  const prewarmDone = ref(0);
  const prewarmTotal = ref(0);
  const playedVersion = ref(localStorage.getItem(PLAYED_VERSION));
  /** The version whose news were closed, or that was already here before there was a card for them. */
  const seenVersion = ref(localStorage.getItem(SEEN_VERSION));
  const news = computed(() => {
    const version = state.value?.version;
    // The first run has the guide instead.
    if (!version || seenVersion.value === version || !state.value?.config.onboarding_seen) return null;
    return releases.value.find((item) => item.is_current && item.notes) ?? null;
  });
  function closeNews() {
    if (!state.value) return;
    seenVersion.value = state.value.version;
    localStorage.setItem(SEEN_VERSION, state.value.version);
  }
  /** The game closed well while this window was open: Home sums the session up. */
  const justPlayed = ref(false);
  const nvFixed = ref(Number(localStorage.getItem(NV_FIXED)));
  const session = ref<Session | null>(null);
  /** False until the last session was read again after a game. */
  const sessionKnown = ref(false);
  const releasesKnown = ref(false);
  const notices = useNotices();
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
      && !clearing.value
      && !installing.value,
  );

  const canPrewarm = computed(
    () =>
      state.value != null
      && state.value.play_block_reason == null
      && !playing.value
      && !prewarming.value
      && !busy.value
      && !launching.value
      && !installing.value,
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

  /** What the bell says while it lasts; the most important last, so it ends on top. */
  const situations = computed((): Situation[] => {
    const current = state.value;
    if (!current) return [];
    const { config: chosen, host } = current;
    const last = sessionKnown.value && !playing.value ? session.value : undefined;
    const lowHeap = last && Boolean(last.nvidia_heap_low) && last.started > nvFixed.value;
    const cold = last && last.cache_warm === false;
    return [
      { id: "onedrive", detail: current.game_dir ?? "", on: current.on_onedrive },
      { id: "diagnostics", detail: "", on: chosen.d3d12_debug },
      {
        id: "low_vram", detail: String(host.vram_gb),
        on: host.vram_gb > 0 && host.vram_gb <= 8 && chosen.profile === "SeriesX",
      },
      { id: "nv_heap", detail: "", on: last === undefined ? null : Boolean(lowHeap) },
      {
        id: "update_ready", detail: newRelease.value?.tag ?? "",
        on: updateCode.value === "restart" ? false : releasesKnown.value ? newRelease.value != null : null,
      },
      { id: "update_restart", detail: "", on: updateCode.value === "restart" },
      // The next opening has shaders and pipelines to make, which can look like a freeze.
      {
        id: "slow_open", detail: firstOpen.value ? current.version : "cold",
        on: !current.game_ready ? null : firstOpen.value ? true : last === undefined ? null : Boolean(cold),
      },
    ];
  });
  watch(situations, (now) => notices.track(now));

  const cardLost = computed(() => crash.value != null && DXGI_DEVICE_LOST.includes(crash.value.exit_code >>> 0));
  const crashHint = computed(() => {
    if (!crash.value) return "";
    const unsigned = crash.value.exit_code >>> 0;
    if (cardLost.value) return t("crash.deviceHung");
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

  async function loadSession() {
    try {
      session.value = await invoke<Session | null>("last_session");
      sessionKnown.value = true;
    } catch (error) {
      // Only the "last session" card goes without.
      console.warn(error);
      session.value = null;
    }
  }
  // Before the watchers of what it changes, so none reads the session of the game before.
  watch(playing, (active) => {
    sessionKnown.value = false;
    if (!active) playedVersion.value = localStorage.getItem(PLAYED_VERSION);
    void loadSession();
  }, { flush: "sync" });

  function reportFailure(error: unknown) {
    console.warn(error);
    notices.post("action_failed", String(error));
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

  async function chooseGoal(goal: Goal) {
    if (!state.value) return;
    Object.assign(state.value.config, goalSettings(goal, state.value.host));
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
      releasesKnown.value = !event.offline;
      releases.value = event.releases;
      releasesOffline.value = event.offline;
      releasesReserve.value = event.reserve;
      updateError.value = "";
      const newer = event.releases.find((item) => item.is_newer && !item.prerelease);
      updateTag.value = newer?.tag ?? "";
      updateCode.value = newer ? "tag" : event.offline ? "offline" : "updated";
    }
    if (event.kind === "downloading") {
      updateCode.value = event.progress;
      updatePercent.value = event.percent;
    }
    if (event.kind === "installed") {
      updateCode.value = event.restart_needed ? "restart" : "updated";
    }
    if (event.kind === "error") {
      // A failed check already shows in Versions; being offline is no news.
      if (installing.value) notices.post("update_failed", event.message);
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
      void loadSession();
      const code = payload.payload.message;
      if (!payload.payload.ok && ["prepare_canceled", "no_shaders", "no_prepare_summary"].includes(code)) {
        notices.post(code, "", { id: "prewarm" });
      } else {
        notices.post(payload.payload.ok ? "prewarm_done" : "prewarm_failed", code, { id: "prewarm" });
      }
    });
    unlistenExit = await listen<GameExited>("game-exited", async (payload) => {
      playing.value = false;
      if (payload.payload.exit_code === 0) {
        crash.value = null;
        await loadSession();
        justPlayed.value = true;
        return;
      }
      crash.value = payload.payload;
      // The banner is on the screen until dismissed; this one is for later.
      notices.post("crash", String(payload.payload.exit_code), { shown: true });
      trouble.value = "crash";
      section.value = "support";
      const window = getCurrentWindow();
      await window.unminimize();
      await window.setFocus();
    });
    await start();
  });

  /** What reading the settings had to say. */
  function postStatus() {
    if (state.value?.status) notices.post(state.value.status, state.value.status_detail);
  }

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
    if (!sessionKnown.value) void loadSession();
    postStatus();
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

  /** `safe`: without the extras. `detailed`: with DRED, to look into a crash. Both for this time only. */
  async function play(options: PlayOptions = {}) {
    if (!canPlay.value || !state.value || nvAsk.value) return;
    let warning = "";
    if (state.value.host.is_nvidia) {
      launching.value = true;
      const heap = await invoke<"enough" | "low" | "unknown">("check_nv_profile").catch(() => "unknown");
      launching.value = false;
      if (heap === "enough") localStorage.removeItem(NV_REFUSED);
      else if (localStorage.getItem(NV_REFUSED) == null) {
        if (heap === "low") {
          nvAsk.value = options;
          return;
        }
        warning = "nv_profile_unknown";
      }
    }
    await launch(options, warning);
  }

  /** The answer to `nvAsk`; whatever comes of it, the game opens. */
  async function answerNvAsk(apply: boolean) {
    const options = nvAsk.value;
    if (!options || nvApplying.value) return;
    let warning = "";
    if (apply) {
      nvApplying.value = true;
      const applied = await applyNvProfile();
      nvApplying.value = false;
      if (!applied) warning = "nv_profile_skipped";
    } else {
      localStorage.setItem(NV_REFUSED, "1");
      warning = "nv_profile_skipped";
    }
    nvAsk.value = null;
    await launch(options, warning);
  }

  async function launch({ safe = false, detailed = false }: PlayOptions, warning = "") {
    if (!canPlay.value || !state.value) return;
    launching.value = true;
    crash.value = null;
    try {
      const outcome = await invoke<LaunchOutcome>("launch_game", { safe, detailed });
      justPlayed.value = false;
      playing.value = true;
      localStorage.setItem(PLAYED_VERSION, state.value.version);
      if (warning) notices.post(warning, "", { id: "nv_profile" });
      if (outcome.warning) notices.post(outcome.warning);
      const window = getCurrentWindow();
      if (outcome.post_launch === "Minimize") await window.minimize();
      if (outcome.post_launch === "Close") await window.close();
    } catch (error) {
      notices.post(String(error));
    } finally {
      launching.value = false;
    }
  }

  async function clearCache() {
    if (!state.value) return;
    confirmCache.value = false;
    busy.value = true;
    clearing.value = true;
    notices.post("cache_clearing", "", { id: "cache" });
    try {
      const report = await invoke<CacheReport>("clear_cache");
      state.value.cache_bytes = report.cache_bytes;
      state.value.cache_error = null;
      void loadSession();
      notices.post("cache_cleared", formatBytes(report.freed_bytes), { id: "cache" });
    } catch (error) {
      notices.post(String(error), "", { id: "cache" });
    } finally {
      busy.value = false;
      clearing.value = false;
    }
  }

  async function openPath(target: "folder" | "log" | "user_env") {
    if (!state.value) return;
    try {
      await invoke("open_paths", { target });
      if (target === "folder") notices.post("folder_opened");
      else if (target === "log") notices.post("log_opened");
    } catch (error) {
      notices.post(String(error));
    }
  }

  async function zipLogs() {
    if (!state.value) return;
    busy.value = true;
    try {
      await invoke<string>("zip_logs");
      notices.post("zip_logs_done");
    } catch (error) {
      notices.post(String(error));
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
      notices.post("prewarm_started", "", { id: "prewarm" });
    } catch (error) {
      prewarming.value = false;
      notices.post(String(error), "", { id: "prewarm" });
    }
  }

  async function stopPrewarm() {
    if (!prewarming.value) return;
    try {
      await invoke("stop_prepare_shaders");
    } catch (error) {
      notices.post(String(error));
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
    postStatus();
    const budget = state.value.config.stream_budget_mb;
    streamCustom.value = budget != null ? String(budget) : "";
  }

  async function restoreBackup(name: string) {
    busy.value = true;
    try {
      await invoke("restore_backup", { name });
      notices.post("restored");
    } catch (error) {
      notices.post(String(error));
    } finally {
      busy.value = false;
    }
    await loadSupport();
  }

  async function cleanOldVersions() {
    try {
      await invoke("clean_old_versions");
    } catch (error) {
      notices.post(String(error));
    }
    await loadSupport();
  }

  async function deleteBackup(name: string) {
    try {
      await invoke("delete_backup", { name });
    } catch (error) {
      notices.post(String(error));
    }
    await loadSupport();
  }

  async function backupSaves() {
    if (!state.value) return;
    busy.value = true;
    try {
      await invoke<string>("backup_saves");
      notices.post("saves_backed_up");
      await loadSupport();
    } catch (error) {
      notices.post(String(error));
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
      notices.post("update_failed", String(error));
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

  /** Resolves once the driver's value was read back; says what happened in a notice. */
  async function applyNvProfile() {
    try {
      await invoke("apply_nv_profile");
      nvFixed.value = session.value?.started ?? 0;
      localStorage.setItem(NV_FIXED, String(nvFixed.value));
      localStorage.removeItem(NV_REFUSED);
      notices.post("nv_profile_applied", "", { id: "nv_profile" });
      return true;
    } catch (error) {
      const code = String(error);
      localStorage.setItem(NV_REFUSED, "1");
      if (code.startsWith("nv_profile_")) notices.post(code, "", { id: "nv_profile" });
      else reportFailure(error);
      return false;
    }
  }

  async function fixNvHeap() {
    if (nvApplying.value) return;
    nvApplying.value = true;
    await applyNvProfile();
    nvApplying.value = false;
  }

  async function disableDiagnostics() {
    if (state.value?.config.d3d12_debug) await choose("d3d12_debug", false);
  }

  async function installDlss() {
    if (installingDlss.value || playing.value) return;
    installingDlss.value = true;
    try {
      await invoke("install_dlss");
      notices.post("dlss_installed");
      support.value = await invoke<SupportInfo>("support_info");
    } catch (error) {
      notices.post(String(error));
    } finally {
      installingDlss.value = false;
    }
  }

  async function openLink(kind: "kofi" | "github" | "github_org" | "docs" | "dlss") {
    if (!state.value) return;
    try {
      await invoke("open_link", { kind });
    } catch (error) {
      notices.post(String(error));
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
    releasesReserve,
    updatePercent,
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
    cardLost,
    reporting,
    trouble,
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
    session,
    notices,
    fixNvHeap,
    nvAsk,
    nvApplying,
    answerNvAsk,
    disableDiagnostics,
    updateLabel,
    splashLines,
    sections,
    crashHint,
    streamIsCustom,
    persist,
    news,
    closeNews,
    justPlayed,
    choose,
    chooseGoal,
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
