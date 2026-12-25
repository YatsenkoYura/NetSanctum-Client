<script lang="ts">
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { open as pickFile, save as pickSavePath } from "@tauri-apps/plugin-dialog";
  import { onMount, tick } from "svelte";
  import { derived } from "svelte/store";
  import PassphrasePrompt from "./PassphrasePrompt.svelte";
  import {
    answerModuleOffer,
    clientModules,
    listModules,
    offerModule,
    openModule,
    permissionText,
    setModuleEnabled,
    setModulePermission,
    uninstallModule,
    type InstalledModule,
    type ModuleOffer,
    type ModulePermission,
  } from "./modules";
  import type { ClientModule, ModuleHost, ModuleStatus } from "./modules/types";
  import {
    bootstrap,
    bindDriveWorkspace,
    mirrorDriveWorkspace,
    listDriveMounts,
    planDriveSync,
    unlinkDriveWorkspace,
    connectNode,
    createModuleShortcut,
    deleteNspPackage,
    diagnoseNode,
    downloadPackage,
    exportNspPackage,
    exportNspToDevice,
    getTheme,
    importNsp,
    importNspFromDevice,
    disconnectNode,
    listNspPackages,
    lockNspSession,
    lockVault,
    renameNspGroup,
    renameNspPackage,
    setNspPackageGroup,
    hideToTray,
    isMobile,
    navigateBack,
    openNode,
    openNodeModule,
    openNspOffline,
    openSealedNspPrompted,
    resetConnection,
    showHome,
    shortcutOnlineAvailable,
    takeIncomingNsp,
    takeMobileShortcut,
    unlockShortcut,
    unlockVault,
    type ConnectionState,
    type DriveChange,
    type DriveMount,
    type DriveSyncPlan,
    type DriveMirrorDirection,
    type DriveMirrorPreview,
    type ImportNspResult,
    type ModuleShortcutTarget,
    type NodeTheme,
    type NspPackage,
  } from "./lib/api";

  // The client's own sections, or the id of a module.
  type View = string;
  type SortKey = "added" | "name" | "size";
  type DownloadState = { status: string; progress: number; message: string };
  // A question asked inside the window instead of the browser's confirm() and
  // prompt(): `input` asks for one line of text, `run` does the work.
  type Dialog = {
    title: string;
    text?: string;
    ok: string;
    danger?: boolean;
    input?: { label: string; value: string; placeholder?: string; list?: string[]; maxlength?: number };
    run: (value: string) => Promise<void> | void;
    cancel?: () => void;
  };
  type Command = { label: string; hint: string; run: () => void };

  let connection: ConnectionState = {
    status: "disconnected",
    node_url: null,
    node_name: null,
    message: null,
  };
  let packages: NspPackage[] = [];
  let driveMounts: DriveMount[] = [];
  let drivePlans: Record<string, DriveSyncPlan> = {};
  let driveBusy = "";
  let driveSyncMessage = "";
  let pendingDriveBind: { workspaceId: number; workspaceTitle: string } | null = null;
  let driveBindPath = "";
  let driveBindError = "";
  let driveBindBusy = false;
  let mirrorMount: DriveMount | null = null;
  let mirrorDirection: DriveMirrorDirection | null = null;
  let nodeUrl = "";
  let masterToken = "";
  let vaultPassword = "";
  let vaultPasswordConfirmation = "";
  let vaultExists = false;
  let allowInsecureHttp = false;
  let rememberWithoutPassword = false;
  let loading = true;
  let mobile = false;
  let passphraseOverlay = false;
  let transferBusy = "";
  let submitting = false;
  let connectionProgress = "";
  let error = "";
  let diagnostics: string[] = [];
  let diagnosticsOpen = false;
  let downloadStatus: DownloadState | null = null;
  let downloadLog: (DownloadState & { at: number })[] = [];
  let shortcutTarget: ModuleShortcutTarget | null = null;
  let shortcutMode: "unlock" | "offline" = "offline";
  let shortcutPassword = "";
  let shortcutError = "";
  let shortcutBusy = false;
  let themeId = "";

  let view: View = "packages";
  let selectedId = "";
  let query = "";
  let groupFilter = "*"; // "*" all, "" ungrouped, otherwise a group name
  let sortKey: SortKey = "added";
  let checked = new Set<string>();
  let editName = "";
  let editGroup = "";
  let editFor = "";
  let editBusy = false;
  let dialog: Dialog | null = null;
  let dialogValue = "";
  let dialogBusy = false;
  let dialogError = "";
  let paletteOpen = false;
  let paletteQuery = "";
  let paletteIndex = 0;
  let toast = "";
  let toastTimer: number | undefined;
  let enabledIds = new Set<string>();
  let installedModules: InstalledModule[] = [];
  /** The installed module whose settings are unfolded. */
  let moduleSettingsId = "";
  let moduleBusy = "";
  const moduleStatus = derived(
    clientModules.map((module) => module.status),
    (all) => Object.fromEntries(all.map((status, index) => [clientModules[index].id, status])) as Record<string, ModuleStatus>,
  );
  let searchInput: HTMLInputElement | undefined;
  let paletteInput: HTMLInputElement | undefined;
  let dialogInput: HTMLInputElement | undefined;
  const appWindow = getCurrentWindow();

  const labels: Record<ConnectionState["status"], string> = {
    connected: "Узел доступен",
    disconnected: "Не подключено",
    vault_locked: "Хранилище заблокировано",
    unreachable: "Узел недоступен",
    credentials_invalid: "Доступ отозван",
  };
  const views: Record<View, string> = {
    packages: "Пакеты",
    downloads: "Загрузки",
    drive: "Drive",
    node: "Узел",
    modules: "Модули",
    ...Object.fromEntries(clientModules.map((module) => [module.id, module.title])),
  };
  const icons: Record<string, string> = {
    packages: '<path d="M3 7l9-4 9 4v10l-9 4-9-4z"/><path d="M3 7l9 4 9-4M12 11v10"/>',
    downloads: '<path d="M12 3v12m-5-5l5 5 5-5M4 21h16"/>',
    drive: '<path d="M20 11a8 8 0 0 0-14.3-4.9L4 8m0-5v5h5M4 13a8 8 0 0 0 14.3 4.9L20 16m0 5v-5h-5"/>',
    modules: '<rect x="4" y="4" width="7" height="7" rx="1"/><rect x="4" y="13" width="7" height="7" rx="1"/><rect x="13" y="13" width="7" height="7" rx="1"/><path d="M16.5 4v7M13 7.5h7"/>',
    ...Object.fromEntries(clientModules.map((module) => [module.id, module.icon])),
    node: '<rect x="3" y="4" width="18" height="7" rx="1"/><rect x="3" y="13" width="18" height="7" rx="1"/><path d="M7 7.5h.01M7 16.5h.01"/>',
    search: '<circle cx="11" cy="11" r="7"/><path d="M20 20l-4-4"/>',
    lock: '<rect x="5" y="11" width="14" height="10" rx="1"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>',
    close: '<path d="M6 6l12 12M18 6L6 18"/>',
    open: '<path d="M14 4h6v6M20 4l-9 9M18 14v6H4V6h6"/>',
    plus: '<path d="M12 5v14M5 12h14"/>',
    edit: '<path d="M4 20h4L19 9l-4-4L4 16z"/>',
  };

  async function initialize() {
    try {
      const [state, mobilePlatform] = await Promise.all([bootstrap(), isMobile()]);
      connection = state.connection;
      await reloadModules();
      packages = await listNspPackages();
      driveMounts = await listDriveMounts();
      vaultExists = state.vault_exists;
      nodeUrl = connection.node_url ?? "";
      mobile = mobilePlatform;
      // Start where there is something to do: a locked vault asks for its
      // password, an empty library for a node.
      view = connection.status === "vault_locked" || packages.length === 0 ? "node" : "packages";
      if (mobilePlatform) {
        const shortcut = await takeMobileShortcut();
        if (shortcut) await handleSmartShortcut(shortcut);
        await openIncomingPackage();
      }
    } catch (cause) {
      error = describeError(cause);
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    const unlisten = listen<ConnectionState>("node-session-expired", (event) => {
      connection = event.payload;
      vaultExists = true;
      nodeUrl = connection.node_url ?? "";
    });
    const unlistenLibrary = listen("library-updated", () => {
      void reloadPackages();
    });
    const unlistenDownload = listen<DownloadState>("download-status", (event) => {
      downloadStatus = event.payload;
      if (event.payload.status !== "downloading") {
        downloadLog = [{ ...event.payload, at: Date.now() }, ...downloadLog].slice(0, 30);
        showToast(event.payload.message);
      }
    });
    // Mobile has no second window, so the native side asks the shell to show the
    // passphrase dialog as an overlay; desktop never emits these.
    const unlistenPromptOpen = listen("passphrase-prompt-requested", () => {
      passphraseOverlay = true;
    });
    const unlistenPromptClose = listen("passphrase-prompt-closed", () => {
      passphraseOverlay = false;
    });
    const unlistenConnection = listen<string>("connection-progress", (event) => {
      connectionProgress = event.payload;
    });
    const unlistenTheme = listen<NodeTheme>("theme-changed", (event) => {
      themeId = event.payload.id;
    });
    void getTheme().then((theme) => (themeId = theme.id), () => {});
    const unlistenDriveStatus = listen<{ status: string; workspace_id: number; message?: string }>(
      "drive-sync-status",
      (event) => {
        driveSyncMessage =
          event.payload.message ??
          (event.payload.status === "complete" ? "Синхронизация завершена" : "Синхронизация выполняется…");
      },
    );
    const unlistenDriveBind = listen<{ workspaceId: number; workspaceTitle: string }>(
      "drive-bind-requested",
      async (event) => {
        error = "";
        view = "drive";
        driveMounts = await listDriveMounts();
        const existing = findMount(event.payload.workspaceId);
        if (existing) {
          await requestDriveSync(existing);
          return;
        }
        pendingDriveBind = event.payload;
        driveBindPath = "";
        driveBindError = "";
      },
    );
    const handleDownloadRequest = (event: Event) => {
      const manifestUrl = (event as CustomEvent<unknown>).detail;
      if (typeof manifestUrl !== "string") return;
      void downloadPackage(manifestUrl)
        .then((queued) => {
          if (!queued) showToast("Этот пакет уже загружается");
        })
        .catch((cause) => {
          error = describeError(cause);
        });
    };
    window.addEventListener("netsanctum-download-request", handleDownloadRequest);
    const handleShortcut = (event: Event) => {
      const target = (event as CustomEvent<Partial<ModuleShortcutTarget>>).detail;
      if (
        typeof target?.nodeOrigin === "string" &&
        typeof target?.moduleId === "string" &&
        typeof target?.moduleTitle === "string" &&
        typeof target?.modulePath === "string"
      ) {
        void handleSmartShortcut(target as ModuleShortcutTarget);
      }
    };
    window.addEventListener("netsanctum-open-shortcut", handleShortcut);
    // Android: an .nsp was opened from a file manager or shared from another app.
    const handleIncomingNsp = () => {
      void openIncomingPackage();
    };
    window.addEventListener("netsanctum-incoming-nsp", handleIncomingNsp);
    void initialize();
    return () => {
      for (const stop of [
        unlisten,
        unlistenLibrary,
        unlistenDownload,
        unlistenPromptOpen,
        unlistenPromptClose,
        unlistenConnection,
        unlistenTheme,
        unlistenDriveBind,
        unlistenDriveStatus,
      ]) {
        void stop.then((off) => off());
      }
      window.removeEventListener("netsanctum-download-request", handleDownloadRequest);
      window.removeEventListener("netsanctum-open-shortcut", handleShortcut);
      window.removeEventListener("netsanctum-incoming-nsp", handleIncomingNsp);
    };
  });

  // ---------- general ----------

  function go(next: View) {
    view = next;
    paletteOpen = false;
    if (next === "packages") groupFilter = "*";
  }

  function showToast(message: string) {
    if (!message) return;
    toast = message;
    window.clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => (toast = ""), 3600);
  }

  async function ask(next: Dialog) {
    dialog = next;
    dialogValue = next.input?.value ?? "";
    dialogError = "";
    await tick();
    dialogInput?.focus();
    dialogInput?.select();
  }

  async function submitDialog() {
    if (!dialog || dialogBusy) return;
    dialogBusy = true;
    dialogError = "";
    try {
      await dialog.run(dialogValue);
      dialog = null;
    } catch (cause) {
      dialogError = describeError(cause);
    } finally {
      dialogBusy = false;
    }
  }

  function describeError(cause: unknown): string {
    if (cause instanceof Error) return cause.message;
    if (typeof cause === "string") return cause;
    if (cause && typeof cause === "object" && "message" in cause && typeof (cause as { message: unknown }).message === "string") {
      return (cause as { message: string }).message;
    }
    return "Не удалось выполнить операцию.";
  }

  function formatSize(bytes: number): string {
    if (bytes < 1024) return `${bytes} Б`;
    if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} КБ`;
    if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} МБ`;
    return `${(bytes / 1024 ** 3).toFixed(1)} ГБ`;
  }

  function formatSavedAt(value: number): string {
    if (!Number.isFinite(value)) return String(value);
    return new Date(value * 1000).toLocaleString("ru", {
      day: "numeric",
      month: "short",
      hour: "2-digit",
      minute: "2-digit",
    });
  }

  function formatTime(ms: number): string {
    return new Date(ms).toLocaleTimeString("ru", { hour: "2-digit", minute: "2-digit" });
  }

  function host(value: string | null): string {
    if (!value) return "";
    try {
      return new URL(value).host;
    } catch {
      return value;
    }
  }

  function normalizedNode(value: string | null): string {
    if (!value) return "";
    try {
      const url = new URL(value);
      const path = url.pathname.replace(/\/+$/, "");
      return `${url.origin}${path}`;
    } catch {
      return "";
    }
  }

  // ---------- connection ----------

  async function connect() {
    error = "";
    if (!rememberWithoutPassword && vaultPassword !== vaultPasswordConfirmation) {
      error = "Пароли локального хранилища не совпадают.";
      return;
    }
    connectionProgress = "Проверяем доступ к узлу…";
    submitting = true;
    try {
      connection = await connectNode({
        node_url: nodeUrl,
        master_token: masterToken,
        vault_password: vaultPassword,
        allow_insecure_http: allowInsecureHttp,
        remember_without_password: mobile && rememberWithoutPassword,
      });
      vaultExists = true;
    } catch (cause) {
      error = describeError(cause);
    } finally {
      masterToken = "";
      vaultPassword = "";
      vaultPasswordConfirmation = "";
      submitting = false;
      connectionProgress = "";
    }
  }

  async function runDiagnostics() {
    diagnosticsOpen = true;
    diagnostics = ["Диагностика запущена…"];
    try {
      diagnostics = await diagnoseNode(nodeUrl, allowInsecureHttp);
    } catch (cause) {
      diagnostics = [`Диагностика не выполнена: ${describeError(cause)}`];
    }
  }

  async function unlock() {
    error = "";
    submitting = true;
    try {
      connection = await unlockVault(vaultPassword);
      if (connection.status === "credentials_invalid") vaultExists = false;
    } catch (cause) {
      error = describeError(cause);
    } finally {
      vaultPassword = "";
      submitting = false;
    }
  }

  async function lock() {
    error = "";
    try {
      connection = await lockVault();
      showToast("Хранилище заблокировано");
    } catch (cause) {
      error = describeError(cause);
    }
  }

  function forgetLocalNode() {
    nodeUrl = "";
    masterToken = "";
    vaultPassword = "";
    vaultPasswordConfirmation = "";
    vaultExists = false;
    allowInsecureHttp = false;
  }

  function disconnect() {
    void ask({
      title: "Отключить узел?",
      text: "Токен и сохранённый адрес удалятся с устройства. Офлайн-пакеты останутся.",
      ok: "Отключить",
      danger: true,
      run: async () => {
        connection = await disconnectNode();
        forgetLocalNode();
      },
    });
  }

  function resetVault() {
    void ask({
      title: "Сбросить хранилище?",
      text: "Сохранённый узел и токен сотрутся, подключиться можно будет заново с токеном. Скачанные пакеты останутся на устройстве.",
      ok: "Сбросить",
      danger: true,
      run: async () => {
        connection = await resetConnection();
        forgetLocalNode();
      },
    });
  }

  async function showNode() {
    error = "";
    try {
      await openNode();
    } catch (cause) {
      error = describeError(cause);
    }
  }

  // ---------- drive ----------

  function driveKey(mount: DriveMount): string {
    return `${mount.node_origin}\n${mount.workspace_id}`;
  }

  function findMount(workspaceId: number): DriveMount | undefined {
    const currentOrigin = connection.node_url ? normalizedNode(connection.node_url) : "";
    return (
      driveMounts.find(
        (m) => (currentOrigin ? normalizedNode(m.node_origin) === currentOrigin : true) && m.workspace_id === workspaceId,
      ) ?? driveMounts.find((m) => m.workspace_id === workspaceId)
    );
  }

  function changeDriveFolder(mount: DriveMount) {
    mirrorMount = null;
    pendingDriveBind = { workspaceId: mount.workspace_id, workspaceTitle: mount.workspace_title };
    driveBindPath = mount.local_path;
    driveBindError = "";
  }

  async function checkDrive(mount: DriveMount) {
    const key = driveKey(mount);
    driveBusy = key;
    error = "";
    try {
      drivePlans = { ...drivePlans, [key]: await planDriveSync(mount.node_origin, mount.workspace_id) };
    } catch (cause) {
      error = describeError(cause);
    } finally {
      driveBusy = "";
    }
  }

  async function requestDriveSync(mount: DriveMount) {
    const key = driveKey(mount);
    driveBusy = key;
    error = "";
    driveSyncMessage = "";
    try {
      const plan = await planDriveSync(mount.node_origin, mount.workspace_id);
      drivePlans = { ...drivePlans, [key]: plan };
      mirrorDirection = plan.local_changes > plan.remote_changes ? "pc_to_server" : "server_to_pc";
      mirrorMount = mount;
    } catch (cause) {
      error = describeError(cause);
    } finally {
      driveBusy = "";
    }
  }

  function previewWork(p: DriveMirrorPreview): number {
    return p.files_to_copy + p.folders_to_create + p.files_to_replace + p.folders_to_replace + p.files_to_delete + p.folders_to_delete;
  }

  function previewDestructive(p: DriveMirrorPreview): number {
    return p.files_to_replace + p.folders_to_replace + p.files_to_delete + p.folders_to_delete;
  }

  let mirrorError = "";
  async function syncDrive(mount: DriveMount, direction: DriveMirrorDirection) {
    const key = driveKey(mount);
    driveBusy = key;
    mirrorError = "";
    try {
      const snapshot = drivePlans[key]?.snapshot_id;
      if (!snapshot) throw new Error("План синхронизации устарел. Сравните ещё раз.");
      const result = await mirrorDriveWorkspace(mount.node_origin, mount.workspace_id, direction, snapshot);
      mirrorMount = null;
      driveSyncMessage = `Точная копия создана: скопировано ${result.copied_files}, заменено ${result.replaced_files}, удалено ${result.deleted_files} файлов.`;
      showToast(driveSyncMessage);
      drivePlans = { ...drivePlans, [key]: await planDriveSync(mount.node_origin, mount.workspace_id) };
      driveMounts = await listDriveMounts();
    } catch (cause) {
      mirrorError = describeError(cause);
    } finally {
      driveBusy = "";
    }
  }

  async function submitDriveBind() {
    if (driveBindBusy || !pendingDriveBind) return;
    const path = driveBindPath.trim();
    if (!path) {
      driveBindError = "Укажите путь к локальной папке.";
      return;
    }
    const target = pendingDriveBind;
    driveBindBusy = true;
    driveBindError = "";
    try {
      await bindDriveWorkspace(target.workspaceId, target.workspaceTitle, path);
      driveMounts = await listDriveMounts();
      pendingDriveBind = null;
      const mounted = findMount(target.workspaceId);
      if (mounted) await requestDriveSync(mounted);
    } catch (cause) {
      driveBindError = describeError(cause);
    } finally {
      driveBindBusy = false;
    }
  }

  function unbindDrive(mount: DriveMount) {
    void ask({
      title: `Отвязать «${mount.workspace_title}»?`,
      text: "Синхронизация прекратится. Файлы в локальной папке и на узле останутся.",
      ok: "Отвязать",
      danger: true,
      run: async () => {
        await unlinkDriveWorkspace(mount.node_origin, mount.workspace_id);
        driveMounts = await listDriveMounts();
        const { [driveKey(mount)]: _, ...rest } = drivePlans;
        drivePlans = rest;
      },
    });
  }

  function changeLabel(change: DriveChange): { side: string; text: string } {
    const a = change.action;
    if (a.startsWith("Conflict")) return { side: "conflict", text: "⚠ конфликт" };
    if (a.startsWith("Push")) return { side: "push", text: a === "PushDelete" ? "↑ удалить на узле" : "↑ на узел" };
    if (a.startsWith("Pull")) return { side: "pull", text: a === "PullDelete" ? "↓ удалить здесь" : "↓ с узла" };
    return { side: "", text: a === "FastForward" ? "= совпадает" : a };
  }

  // ---------- library ----------

  function packageGroup(item: NspPackage): string {
    return item.group_name?.trim() ?? "";
  }

  function packageTitle(item: NspPackage): string {
    return item.display_alias?.trim() || item.package_title?.trim() || item.container_id.slice(0, 8);
  }

  function packageModule(item: NspPackage): string {
    return item.module_title?.trim() || item.module_id?.trim() || "NSP";
  }

  function packageSubtitle(item: NspPackage): string {
    return item.node_origin ? `${packageModule(item)} · ${host(item.node_origin)}` : packageModule(item);
  }

  async function reloadPackages() {
    packages = await listNspPackages();
    const ids = new Set(packages.map((item) => item.container_id));
    if (selectedId && !ids.has(selectedId)) selectedId = "";
    if ([...checked].some((id) => !ids.has(id))) checked = new Set([...checked].filter((id) => ids.has(id)));
  }

  // Groups are only names: one exists while some package carries it.
  $: groupNames = [...new Set(packages.map(packageGroup).filter(Boolean))].sort((a, b) => a.localeCompare(b));
  $: ungroupedCount = packages.filter((item) => !packageGroup(item)).length;
  $: totalSize = packages.reduce((sum, item) => sum + item.file_size, 0);
  $: shown = filterPackages(packages, query, groupFilter, sortKey);
  $: selected = packages.find((item) => item.container_id === selectedId) ?? null;
  $: allShownChecked = shown.length > 0 && shown.every((item) => checked.has(item.container_id));
  $: downloading = downloadStatus?.status === "downloading" ? downloadStatus : null;
  $: driveChanged = Object.values(drivePlans).filter((p) => p.local_changes + p.remote_changes + p.conflicts.length > 0).length;
  $: activeModules = clientModules.filter((module) => enabledIds.has(module.id));
  $: tabOrder = ["packages", "downloads", "drive", ...activeModules.map((module) => module.id), ...(installedModules.length ? ["modules"] : []), "node"];
  $: moduleHost = {
    mobile,
    packages,
    packageTitle,
    packageSubtitle,
    formatSize,
    describeError,
    reloadPackages: () => void reloadPackages(),
  } satisfies ModuleHost;
  $: connected = connection.status === "connected";
  $: if (selected && editFor !== selected.container_id) {
    editFor = selected.container_id;
    editName = selected.display_alias?.trim() ?? "";
    editGroup = packageGroup(selected);
  }

  function filterPackages(items: NspPackage[], text: string, group: string, sort: SortKey): NspPackage[] {
    const needle = text.trim().toLowerCase();
    const result = items.filter((item) => {
      if (group !== "*" && packageGroup(item) !== group) return false;
      if (!needle) return true;
      return [packageTitle(item), item.package_title, item.module_title, item.module_id, item.node_origin, item.group_name, item.container_id]
        .join(" ")
        .toLowerCase()
        .includes(needle);
    });
    if (sort === "name") result.sort((a, b) => packageTitle(a).localeCompare(packageTitle(b), "ru"));
    else if (sort === "size") result.sort((a, b) => b.file_size - a.file_size);
    else result.sort((a, b) => b.added_at - a.added_at);
    return result;
  }

  function toggleChecked(id: string) {
    if (checked.has(id)) checked.delete(id);
    else checked.add(id);
    checked = new Set(checked);
  }

  function toggleAllShown() {
    const all = allShownChecked;
    for (const item of shown) {
      if (all) checked.delete(item.container_id);
      else checked.add(item.container_id);
    }
    checked = new Set(checked);
  }

  function checkedPackages(): NspPackage[] {
    return packages.filter((item) => checked.has(item.container_id));
  }

  async function saveEditing(item: NspPackage) {
    editBusy = true;
    error = "";
    try {
      if (editName.trim() !== (item.display_alias?.trim() ?? "")) {
        await renameNspPackage(item.container_id, editName);
      }
      if (editGroup.trim() !== packageGroup(item)) {
        await setNspPackageGroup(item.container_id, editGroup.trim() || null);
      }
      await reloadPackages();
      editFor = "";
      showToast("Сохранено");
    } catch (cause) {
      error = describeError(cause);
    } finally {
      editBusy = false;
    }
  }

  function renameGroup(from: string) {
    void ask({
      title: "Переименовать группу",
      text: "Новое имя получат все пакеты группы. Имя существующей группы объединит их.",
      ok: "Переименовать",
      input: { label: "Имя группы", value: from, list: groupNames, maxlength: 64 },
      run: async (value) => {
        const to = value.trim();
        if (!to || to === from) return;
        await renameNspGroup(from, to);
        await reloadPackages();
        if (groupFilter === from) groupFilter = to;
      },
    });
  }

  function moveChecked() {
    const items = checkedPackages();
    void ask({
      title: `Группа для ${items.length} ${plural(items.length, "пакета", "пакетов", "пакетов")}`,
      ok: "Переместить",
      input: { label: "Группа", value: "", placeholder: "Пусто: без группы", list: groupNames, maxlength: 64 },
      run: async (value) => {
        for (const item of items) await setNspPackageGroup(item.container_id, value.trim() || null);
        await reloadPackages();
        checked = new Set();
      },
    });
  }

  function deleteChecked() {
    const items = checkedPackages();
    void ask({
      title: `Удалить ${items.length} ${plural(items.length, "пакет", "пакета", "пакетов")}?`,
      text: "Файлы пакетов сотрутся с этого устройства. На узле они останутся.",
      ok: "Удалить",
      danger: true,
      run: async () => {
        for (const item of items) await deleteNspPackage(item.container_id);
        checked = new Set();
        await reloadPackages();
      },
    });
  }

  async function exportChecked() {
    const items = checkedPackages();
    error = "";
    transferBusy = "bulk";
    try {
      if (mobile) {
        for (const item of items) await exportNspToDevice(item.container_id, exportFileName(item), false);
        showToast(`Экспортировано: ${items.length}`);
        return;
      }
      const folder = await pickFile({ directory: true, multiple: false, title: "Папка для экспорта" });
      if (typeof folder !== "string") return;
      const separator = folder.includes("\\") && !folder.includes("/") ? "\\" : "/";
      const used = new Set<string>();
      for (const item of items) {
        let name = exportFileName(item);
        if (used.has(name)) name = name.replace(/\.nsp$/, ` ${item.container_id.slice(0, 6)}.nsp`);
        used.add(name);
        await exportNspPackage(item.container_id, `${folder.replace(/[\\/]+$/, "")}${separator}${name}`, false);
      }
      showToast(`Экспортировано в ${folder}: ${items.length}`);
    } catch (cause) {
      error = describeError(cause);
    } finally {
      transferBusy = "";
    }
  }

  function plural(n: number, one: string, few: string, many: string): string {
    const m10 = n % 10;
    const m100 = n % 100;
    if (m10 === 1 && m100 !== 11) return one;
    if (m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14)) return few;
    return many;
  }

  async function openPackage(item: NspPackage) {
    error = "";
    try {
      if (item.is_sealed) {
        // Asked for in its own window and checked natively; a wrong phrase asks
        // again there. The phrase never reaches this shell.
        await openSealedNspPrompted(item.container_id, packageTitle(item));
      } else {
        await openNspOffline(item.container_id);
      }
    } catch (cause) {
      error = describeError(cause);
    }
  }

  async function forgetPackageKey(item: NspPackage) {
    try {
      await lockNspSession(item.container_id);
      await reloadPackages();
      showToast("Ключ пакета забыт");
    } catch (cause) {
      error = describeError(cause);
    }
  }

  function importNotice(result: ImportNspResult): string {
    return result.status === "already_present"
      ? `«${packageTitle(result.package)}» уже есть в библиотеке.`
      : `Добавлено: «${packageTitle(result.package)}».`;
  }

  // Android hands an "open with" .nsp to the native side, which keeps a private
  // copy until the shell takes it: import it, then open it like any package.
  async function openIncomingPackage() {
    try {
      const result = await takeIncomingNsp();
      if (!result) return;
      error = "";
      await reloadPackages();
      showToast(importNotice(result));
      await openPackage(result.package);
    } catch (cause) {
      error = describeError(cause);
    }
  }

  async function importPackage() {
    error = "";
    transferBusy = "import";
    try {
      let result: ImportNspResult | null;
      if (mobile) {
        // content:// URIs from the dialog plugin are not paths Rust can open;
        // the native side picks and copies the file instead.
        result = await importNspFromDevice();
      } else {
        const picked = await pickFile({
          multiple: false,
          directory: false,
          title: "Импортировать офлайн-пакет",
          filters: [{ name: "NetSanctum package", extensions: ["nsp"] }],
        });
        result = typeof picked === "string" ? await importNsp(picked) : null;
      }
      if (!result) return;
      await reloadPackages();
      view = "packages";
      groupFilter = "*";
      selectedId = result.package.container_id;
      showToast(importNotice(result));
    } catch (cause) {
      error = describeError(cause);
    } finally {
      transferBusy = "";
    }
  }

  function exportFileName(item: NspPackage): string {
    const base = packageTitle(item).replace(/[\\/:*?"<>|\u0000-\u001f]+/g, " ").trim().slice(0, 80) || "package";
    return `${base}.nsp`;
  }

  async function exportPackage(item: NspPackage, seal: boolean) {
    error = "";
    transferBusy = `${seal ? "seal" : "copy"}:${item.container_id}`;
    try {
      if (mobile) {
        const location = await exportNspToDevice(item.container_id, exportFileName(item), seal);
        if (location) showToast(`Экспортировано: ${location}`);
        return;
      }
      const destination = await pickSavePath({
        title: seal ? "Экспортировать копию с паролем" : "Экспортировать пакет",
        defaultPath: exportFileName(item),
        filters: [{ name: "NetSanctum package", extensions: ["nsp"] }],
      });
      if (!destination) return;
      if (await exportNspPackage(item.container_id, destination, seal)) showToast(`Экспортировано: ${destination}`);
    } catch (cause) {
      error = describeError(cause);
    } finally {
      transferBusy = "";
    }
  }

  function removePackage(item: NspPackage) {
    void ask({
      title: `Удалить «${packageTitle(item)}»?`,
      text: "Файл пакета сотрётся с этого устройства. На узле он останется.",
      ok: "Удалить",
      danger: true,
      run: async () => {
        await deleteNspPackage(item.container_id);
        checked.delete(item.container_id);
        await reloadPackages();
      },
    });
  }

  function canShortcut(item: NspPackage): boolean {
    return mobile && Boolean(item.node_origin && item.module_id && item.module_title && item.root_url);
  }

  function addModuleShortcut(item: NspPackage) {
    if (!item.node_origin || !item.module_id || !item.module_title || !item.root_url) return;
    const { node_origin, module_id, module_title, root_url } = item;
    void ask({
      title: "Ярлык на рабочий стол",
      text: "Ярлык откроет модуль на узле, а без связи предложит офлайн-версию.",
      ok: "Создать",
      input: { label: "Название ярлыка", value: `${module_title} · ${host(node_origin)}`, maxlength: 64 },
      run: async (value) => {
        const name = value.trim();
        if (!name) throw new Error("Введите название ярлыка.");
        await createModuleShortcut(node_origin, module_id, module_title, root_url, name, defaultIconText(module_title));
      },
    });
  }

  function defaultIconText(title: string): string {
    return (
      title
        .trim()
        .split(/\s+/)
        .map((word) => word[0])
        .join("")
        .slice(0, 2)
        .toUpperCase() || "NC"
    );
  }

  async function copyId(id: string) {
    try {
      await navigator.clipboard.writeText(id);
      showToast("ID скопирован");
    } catch {
      showToast("Копирование недоступно");
    }
  }

  // ---------- modules ----------

  function runModule(module: ClientModule, run: () => void) {
    run();
    go(module.id);
  }

  async function reloadModules() {
    const all = await listModules();
    enabledIds = new Set(all.filter((module) => module.enabled).map((module) => module.id));
    installedModules = all.filter((module): module is InstalledModule => module.installed !== null);
  }

  async function withModule(id: string, work: () => Promise<void>) {
    error = "";
    moduleBusy = id;
    try {
      await work();
    } catch (cause) {
      error = describeError(cause);
    } finally {
      moduleBusy = "";
    }
  }

  const switchModule = (id: string, on: boolean) =>
    withModule(id, async () => {
      await setModuleEnabled(id, on);
      if (!on) clientModules.find((module) => module.id === id)?.reset?.();
      await reloadModules();
    });

  // The switch shows what the core answers, so a refused change springs back.
  async function switchPermission(id: string, permission: ModulePermission, input: HTMLInputElement) {
    await withModule(id, () => setModulePermission(id, permission, input.checked));
    await reloadModules().catch((cause) => (error = describeError(cause)));
    input.checked = installedModules.some((module) => module.id === id && module.installed.granted.includes(permission));
  }

  const openInstalled = (module: InstalledModule) => withModule(module.id, () => openModule(module.id));

  const chooseModule = () =>
    withModule("*", async () => {
      let path: string | null = null;
      if (!mobile) {
        const picked = await pickFile({
          multiple: false,
          directory: false,
          title: "Установить модуль",
          filters: [{ name: "NetSanctum module", extensions: ["nsp"] }],
        });
        if (typeof picked !== "string") return;
        path = picked;
      }
      const offer = await offerModule(path);
      if (offer) await askToInstall(offer);
    });

  function askToInstall(offer: ModuleOffer) {
    const update = offer.installed_version !== null;
    const wants = offer.permissions.map((permission) => `«${permissionText[permission].title}»`).join(", ");
    return ask({
      title: update ? `Обновить «${offer.title}»?` : `Установить «${offer.title}»?`,
      text: [
        offer.description,
        update ? `Версия ${offer.installed_version || "неизвестна"} → ${offer.version}. Данные модуля сохранятся.` : `Версия ${offer.version}.`,
        wants
          ? `Просит доступ: ${wants}. ${update ? "После обновления всё снова выключено" : "Сейчас всё выключено"}: включить можно в настройках модуля.`
          : "Доступов не просит.",
        "Клиент не проверяет, кто автор: ставьте только модули, которым доверяете.",
      ]
        .filter(Boolean)
        .join("\n"),
      ok: update ? "Обновить" : "Установить",
      run: async () => {
        await answerModuleOffer(offer.id, true);
        await reloadModules();
        moduleSettingsId = offer.id;
        showToast(update ? `«${offer.title}» обновлён` : `«${offer.title}» установлен`);
      },
      cancel: () => void answerModuleOffer(offer.id, false),
    });
  }

  function removeModule(module: InstalledModule, withData: boolean) {
    void ask({
      title: `Удалить «${module.installed.title}»?`,
      text: withData
        ? "Модуль и всё, что он сохранил на этом устройстве, будут удалены безвозвратно."
        : "Данные модуля останутся на устройстве и вернутся, если установить его снова.",
      ok: "Удалить",
      danger: true,
      run: async () => {
        await uninstallModule(module.id, withData);
        await reloadModules();
      },
    });
  }

  function closeDialog() {
    if (dialogBusy) return;
    dialog?.cancel?.();
    dialog = null;
  }

  // ---------- smart shortcuts (Android) ----------

  function shortcutMatchesConnection(target: ModuleShortcutTarget): boolean {
    return normalizedNode(target.nodeOrigin) === normalizedNode(connection.node_url);
  }

  async function handleSmartShortcut(target: ModuleShortcutTarget) {
    shortcutTarget = target;
    shortcutPassword = "";
    shortcutError = "";
    if (!target.modulePath) {
      shortcutMode = "offline";
      return;
    }
    if (shortcutMatchesConnection(target) && connection.status === "connected") {
      try {
        if (await shortcutOnlineAvailable(target.nodeOrigin)) {
          await openShortcutOnline(target);
          closeShortcut();
          return;
        }
        shortcutError = "Сохранённая онлайн-сессия больше не действует.";
      } catch (cause) {
        shortcutError = `Онлайн-версия недоступна: ${describeError(cause)}`;
      }
    }
    shortcutMode = shortcutMatchesConnection(target) && connection.status === "vault_locked" ? "unlock" : "offline";
  }

  async function openShortcutOnline(target: ModuleShortcutTarget) {
    if (target.modulePath) await openNodeModule(target.modulePath);
    else await openNode();
  }

  async function unlockShortcutTarget() {
    if (!shortcutTarget) return;
    shortcutBusy = true;
    shortcutError = "";
    try {
      connection = await unlockShortcut(shortcutPassword);
      if (connection.status === "connected" && shortcutMatchesConnection(shortcutTarget)) {
        await openShortcutOnline(shortcutTarget);
        closeShortcut();
      } else {
        shortcutMode = "offline";
        shortcutError = connection.message || "Исходный узел сейчас недоступен.";
      }
    } catch (cause) {
      shortcutError = describeError(cause);
    } finally {
      shortcutPassword = "";
      shortcutBusy = false;
    }
  }

  function offlineShortcutPackages(target: ModuleShortcutTarget): NspPackage[] {
    return packages
      .filter(
        (item) =>
          (target.moduleId && item.module_id === target.moduleId) ||
          (target.modulePath && item.root_url === target.modulePath),
      )
      .sort((left, right) => {
        const leftSource = normalizedNode(left.node_origin) === normalizedNode(target.nodeOrigin) ? 1 : 0;
        const rightSource = normalizedNode(right.node_origin) === normalizedNode(target.nodeOrigin) ? 1 : 0;
        return rightSource - leftSource || right.added_at - left.added_at;
      });
  }

  async function openShortcutOffline(item: NspPackage) {
    shortcutBusy = true;
    shortcutError = "";
    try {
      if (item.is_sealed) {
        if (!(await openSealedNspPrompted(item.container_id, packageTitle(item)))) return;
      } else {
        await openNspOffline(item.container_id);
      }
      closeShortcut();
    } catch (cause) {
      shortcutError = describeError(cause);
    } finally {
      shortcutBusy = false;
    }
  }

  function closeShortcut() {
    shortcutTarget = null;
    shortcutPassword = "";
    shortcutError = "";
    shortcutBusy = false;
  }

  // ---------- command palette and keys ----------

  function commands(): Command[] {
    const list: Command[] = [...new Set([...tabOrder, "modules"])].map((key) => ({
      label: `Перейти: ${views[key]}`,
      hint: "раздел",
      run: () => go(key),
    }));
    for (const module of installedModules) {
      if (enabledIds.has(module.id) && !module.installed.broken) {
        list.push({ label: `Открыть: ${module.installed.title}`, hint: "модуль", run: () => void openInstalled(module) });
      }
    }
    list.push({ label: "Импорт .nsp", hint: "действие", run: () => void importPackage() });
    if (connected) list.push({ label: "Открыть узел", hint: "действие", run: () => void showNode() });
    else list.push({ label: vaultExists ? "Разблокировать хранилище" : "Подключиться к узлу", hint: "действие", run: () => go("node") });
    if (connected && !mobile) list.push({ label: "Заблокировать хранилище", hint: "действие", run: () => void lock() });
    for (const module of activeModules) {
      for (const action of module.commands?.() ?? []) {
        list.push({ label: action.label, hint: "действие", run: () => runModule(module, action.run) });
      }
    }
    for (const group of groupNames) {
      list.push({ label: `Группа: ${group}`, hint: "фильтр", run: () => selectGroup(group) });
    }
    for (const item of packages) {
      list.push({
        label: packageTitle(item),
        hint: packageModule(item),
        run: () => {
          go("packages");
          selectedId = item.container_id;
        },
      });
    }
    return list;
  }

  $: paletteMatches = paletteOpen
    ? commands()
        .filter((command) => command.label.toLowerCase().includes(paletteQuery.trim().toLowerCase()))
        .slice(0, 14)
    : [];
  $: if (paletteIndex >= paletteMatches.length) paletteIndex = Math.max(0, paletteMatches.length - 1);

  async function openPalette() {
    paletteOpen = true;
    paletteQuery = "";
    paletteIndex = 0;
    await tick();
    paletteInput?.focus();
  }

  function runPalette(index: number) {
    const command = paletteMatches[index];
    paletteOpen = false;
    command?.run();
  }

  function selectGroup(group: string) {
    view = "packages";
    groupFilter = group;
    selectedId = "";
  }

  function onKey(event: KeyboardEvent) {
    if (passphraseOverlay) return;
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
      event.preventDefault();
      void openPalette();
      return;
    }
    if (paletteOpen) {
      if (event.key === "Escape") paletteOpen = false;
      else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        const n = Math.max(paletteMatches.length, 1);
        paletteIndex = (paletteIndex + (event.key === "ArrowDown" ? 1 : n - 1)) % n;
      } else if (event.key === "Enter") {
        event.preventDefault();
        runPalette(paletteIndex);
      }
      return;
    }
    if (event.key === "Escape") {
      if (dialog) closeDialog();
      else if (pendingDriveBind) pendingDriveBind = null;
      else if (mirrorMount) mirrorMount = null;
      else if (selectedId) selectedId = "";
      return;
    }
    const target = event.target as HTMLElement | null;
    if (dialog || pendingDriveBind || mirrorMount || shortcutTarget) return;
    if (target && /^(INPUT|SELECT|TEXTAREA)$/.test(target.tagName)) return;
    if (view !== "packages") return;
    if (event.key === "/") {
      event.preventDefault();
      searchInput?.focus();
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const index = shown.findIndex((item) => item.container_id === selectedId);
      const next = shown[Math.max(0, Math.min(shown.length - 1, index + (event.key === "ArrowDown" ? 1 : -1)))];
      if (next) {
        selectedId = next.container_id;
        void tick().then(() => document.querySelector(".pkg-row.selected")?.scrollIntoView({ block: "nearest" }));
      }
    } else if (event.key === "Enter" && selected && target?.tagName !== "BUTTON") {
      void openPackage(selected);
    } else if (event.key === "Delete" && selected) {
      removePackage(selected);
    }
  }

  function icon(name: string): string {
    return `<svg class="ico" viewBox="0 0 24 24" aria-hidden="true">${icons[name]}</svg>`;
  }
</script>

<svelte:head>
  <title>Netsanctum Client</title>
</svelte:head>

<svelte:window on:keydown={onKey} />

<div class="shell" class:mobile>
  <header class="top" data-tauri-drag-region>
    {#if !mobile}
      <button type="button" class="seg" title="Назад" aria-label="Назад" on:click={() => navigateBack()}>←</button>
    {/if}
    <button type="button" class="seg brand" title="Главная" on:click={() => (mobile ? go("packages") : showHome())}>NC</button>
    <div class="seg crumb" data-tauri-drag-region>
      {connected ? host(connection.node_url) : "офлайн"} / <b>{views[view]}</b>
    </div>
    <div class="grow" data-tauri-drag-region></div>
    {#if downloading}
      <button type="button" class="seg accent" on:click={() => go("downloads")}>
        {@html icon("downloads")}{Math.round(downloading.progress * 100)}%
      </button>
    {/if}
    <button type="button" class="cmd" on:click={openPalette}>
      {@html icon("search")}<span>Пакеты, разделы, команды</span><kbd>Ctrl K</kbd>
    </button>
    {#if !mobile}
      <div class="win">
        <button type="button" title="Свернуть" aria-label="Свернуть" on:click={() => appWindow.minimize()}>−</button>
        <button type="button" title="Развернуть" aria-label="Развернуть" on:click={() => appWindow.toggleMaximize()}>□</button>
        <button type="button" class="hide" title="Скрыть в трей" aria-label="Скрыть в трей" on:click={() => hideToTray()}>×</button>
      </div>
    {/if}
  </header>

  {#if loading}
    <div class="loading" aria-live="polite">Проверяю локальное хранилище и соединение…</div>
  {:else}
    <div class="body">
      <aside class="rail" aria-label="Навигация">
        <div class="node-card">
          <div class="node-name">
            <i class="dot" class:on={connected} class:warn={connection.status === "vault_locked" || connection.status === "unreachable"}></i>
            <span>{connection.node_url ? host(connection.node_url) : "Узел не выбран"}</span>
          </div>
          <div class="small muted">{labels[connection.status]}</div>
          {#if connected}
            <div class="node-actions">
              <button type="button" class="btn pri sm" on:click={showNode}>{@html icon("open")} Открыть узел</button>
              {#if !mobile}
                <button type="button" class="btn sm" title="Заблокировать хранилище" aria-label="Заблокировать хранилище" on:click={lock}>
                  {@html icon("lock")}
                </button>
              {/if}
            </div>
          {:else}
            <button type="button" class="btn pri sm" on:click={() => go("node")}>
              {vaultExists && connection.status !== "credentials_invalid" ? "Разблокировать" : "Подключиться"}
            </button>
          {/if}
        </div>

        <nav class="nav">
          <button type="button" class:on={view === "packages" && groupFilter === "*"} on:click={() => selectGroup("*")}>
            {@html icon("packages")} Пакеты <span class="count">{packages.length}</span>
          </button>
          {#each groupNames as group (group)}
            <div class="group-item">
              <button type="button" class="sub" class:on={view === "packages" && groupFilter === group} on:click={() => selectGroup(group)}>
                <span class="ellipsis">{group}</span>
                <span class="count">{packages.filter((item) => packageGroup(item) === group).length}</span>
              </button>
              <button type="button" class="rename" title="Переименовать группу" aria-label="Переименовать группу {group}" on:click={() => renameGroup(group)}>
                {@html icon("edit")}
              </button>
            </div>
          {/each}
          {#if groupNames.length > 0 && ungroupedCount > 0}
            <button type="button" class="sub" class:on={view === "packages" && groupFilter === ""} on:click={() => selectGroup("")}>
              Без группы <span class="count">{ungroupedCount}</span>
            </button>
          {/if}
        </nav>
        <nav class="nav">
          <button type="button" class:on={view === "downloads"} on:click={() => go("downloads")}>
            {@html icon("downloads")} Загрузки
            {#if downloading}<span class="badge">{Math.round(downloading.progress * 100)}%</span>{/if}
          </button>
          <button type="button" class:on={view === "drive"} on:click={() => go("drive")}>
            {@html icon("drive")} Drive
            {#if driveChanged}<span class="badge">{driveChanged}</span>{:else}<span class="count">{driveMounts.length}</span>{/if}
          </button>
          {#each activeModules as module (module.id)}
            {@const badge = $moduleStatus[module.id].badge}
            <button type="button" class:on={view === module.id} on:click={() => go(module.id)}>
              {@html icon(module.id)} {module.title}
              {#if badge}<span class="badge">{badge}</span>{/if}
            </button>
          {/each}
          {#each installedModules as module (module.id)}
            {#if enabledIds.has(module.id) && !module.installed.broken}
              <button type="button" on:click={() => openInstalled(module)}>
                {@html icon("modules")} <span class="ellipsis">{module.installed.title}</span>
              </button>
            {/if}
          {/each}
          <button type="button" class:on={view === "node"} on:click={() => go("node")}>
            {@html icon("node")} Узел
          </button>
          <button type="button" class:on={view === "modules"} on:click={() => go("modules")}>
            {@html icon("modules")} Модули
          </button>
        </nav>
      </aside>

      <main class="main">
        {#if error}
          <div class="alert banner" role="alert">
            <span>{error}</span>
            <button type="button" class="close" aria-label="Скрыть ошибку" on:click={() => (error = "")}>{@html icon("close")}</button>
          </div>
        {/if}

        {#if view === "packages"}
          <div class="head">
            <h1>{groupFilter === "*" ? "Пакеты" : groupFilter === "" ? "Без группы" : groupFilter}</h1>
            {#if groupFilter !== "*" && groupFilter !== ""}
              <button type="button" class="btn sm ghost" on:click={() => renameGroup(groupFilter)}>Переименовать</button>
            {/if}
            <span class="spacer"></span>
            {#each activeModules as module (module.id)}
              {#if module.launch}
                {@const launch = module.launch}
                <button type="button" class="btn" on:click={() => runModule(module, launch.run)}>{@html icon(module.id)} {launch.label}</button>
              {/if}
            {/each}
            <button type="button" class="btn pri" disabled={transferBusy !== ""} on:click={importPackage}>
              {@html icon("plus")} {transferBusy === "import" ? "Импорт…" : "Импорт .nsp"}
            </button>
          </div>
          <div class="tools" class:hidden={packages.length === 0}>
            <div class="search">
              {@html icon("search")}
              <input bind:this={searchInput} bind:value={query} type="search" placeholder="Поиск: название, модуль, узел, ID" aria-label="Поиск пакетов" />
            </div>
            <select bind:value={groupFilter} aria-label="Группа" on:change={() => (selectedId = "")}>
              <option value="*">Все группы</option>
              {#each groupNames as group}<option value={group}>{group}</option>{/each}
              <option value="">Без группы</option>
            </select>
            <select bind:value={sortKey} aria-label="Сортировка">
              <option value="added">Сначала новые</option>
              <option value="name">По названию</option>
              <option value="size">По размеру</option>
            </select>
          </div>

          {#if checked.size > 0}
            <div class="bulk">
              <b>Выбрано: {checked.size}</b>
              <button type="button" class="btn sm" on:click={moveChecked}>Сменить группу</button>
              <button type="button" class="btn sm" disabled={transferBusy !== ""} on:click={exportChecked}>
                {transferBusy === "bulk" ? "Экспорт…" : "Экспорт"}
              </button>
              <button type="button" class="btn sm bad" on:click={deleteChecked}>Удалить</button>
              <button type="button" class="btn sm ghost" on:click={() => (checked = new Set())}>Снять выбор</button>
            </div>
          {/if}

          {#if downloading}
            <div class="strip">
              <span>{@html icon("downloads")} {downloading.message || "Загрузка пакета"}</span>
              <span class="mono small">{Math.round(downloading.progress * 100)}%</span>
              <div class="bar"><i style:width="{downloading.progress * 100}%"></i></div>
            </div>
          {/if}

          {#if packages.length === 0}
            <div class="empty-state">
              <h2>Пакетов пока нет</h2>
              <p>Подключитесь к узлу и нажмите «Сохранить на устройство» в модуле, импортируйте файл .nsp или примите пакет по сети.</p>
              <div class="row-actions">
                <button type="button" class="btn pri" on:click={importPackage}>Импорт .nsp</button>
                {#if !connected}<button type="button" class="btn" on:click={() => go("node")}>Подключиться к узлу</button>{/if}
              </div>
            </div>
          {:else}
            <div class="list" aria-label="Пакеты">
              <div class="pkg-row head-row">
                <input type="checkbox" checked={allShownChecked} on:change={toggleAllShown} aria-label="Выбрать все" />
                <button type="button" class:on={sortKey === "name"} on:click={() => (sortKey = "name")}>Название</button>
                <span class="c-group">Группа</span>
                <span class="c-seal">Защита</span>
                <button type="button" class="num" class:on={sortKey === "size"} on:click={() => (sortKey = "size")}>Размер</button>
                <button type="button" class="c-date" class:on={sortKey === "added"} on:click={() => (sortKey = "added")}>Сохранён</button>
              </div>
              {#each shown as item (item.container_id)}
                <div
                  class="pkg-row"
                  class:selected={selectedId === item.container_id}
                  role="presentation"
                  on:dblclick={(event) => !(event.target as HTMLElement).closest("input") && openPackage(item)}
                >
                  <input
                    type="checkbox"
                    checked={checked.has(item.container_id)}
                    on:change={() => toggleChecked(item.container_id)}
                    aria-label="Выбрать «{packageTitle(item)}»"
                  />
                  <button type="button" class="name" title="Двойной щелчок или Enter: открыть" on:click={() => (selectedId = item.container_id)}>
                    <b>{packageTitle(item)}</b>
                    <small>
                      {item.is_sealed ? (item.is_unlocked ? "пароль, открыт · " : "с паролем · ") : ""}{packageSubtitle(item)}{item.display_alias && item.package_title ? ` · ${item.package_title}` : ""}
                    </small>
                  </button>
                  <span class="c-group">{#if packageGroup(item)}<span class="tag">{packageGroup(item)}</span>{:else}<span class="muted small">—</span>{/if}</span>
                  <span class="c-seal">
                    {#if item.is_sealed}
                      <span class="tag" class:warn={item.is_unlocked}>{@html icon("lock")} {item.is_unlocked ? "открыт" : "пароль"}</span>
                    {:else}
                      <span class="muted small">открытый</span>
                    {/if}
                  </span>
                  <span class="num">{formatSize(item.file_size)}</span>
                  <span class="c-date">{formatSavedAt(item.added_at)}</span>
                </div>
              {:else}
                <div class="empty">
                  Ничего не нашлось.
                  <button type="button" class="btn sm" on:click={() => { query = ""; groupFilter = "*"; }}>Сбросить фильтр</button>
                </div>
              {/each}
            </div>
          {/if}
        {:else if view === "downloads"}
          <div class="head">
            <h1>Загрузки</h1>
            <span class="spacer"></span>
            {#if downloadLog.length}<button type="button" class="btn sm ghost" on:click={() => (downloadLog = [])}>Очистить журнал</button>{/if}
          </div>
          <div class="section cards">
            <article class="card">
              {#if downloading}
                <div class="card-head">
                  <div class="card-title"><b>{downloading.message || "Загрузка пакета"}</b><small>с узла {host(connection.node_url)}</small></div>
                  <span class="tag acc">{Math.round(downloading.progress * 100)}%</span>
                </div>
                <div class="card-body"><div class="bar"><i style:width="{downloading.progress * 100}%"></i></div></div>
              {:else}
                <div class="card-head">
                  <div class="card-title">
                    <b>Сейчас ничего не загружается</b>
                    <small>Загрузка начинается на узле: «Сохранить на устройство» в модуле</small>
                  </div>
                  {#if connected}<button type="button" class="btn sm" on:click={showNode}>{@html icon("open")} Открыть узел</button>{/if}
                </div>
              {/if}
            </article>
            {#if downloadLog.length}
              <article class="card">
                {#each downloadLog as entry}
                  <div class="card-row">
                    <div class="card-title"><b>{entry.message}</b><small>{formatTime(entry.at)}</small></div>
                    <span class="tag" class:acc={entry.status === "ready"} class:bad={entry.status === "failed"}>
                      {entry.status === "ready" ? "готово" : entry.status === "failed" ? "ошибка" : entry.status === "cancelled" ? "отменено" : entry.status}
                    </span>
                  </div>
                {/each}
              </article>
            {:else}
              <p class="note">Журнал этого запуска пуст.</p>
            {/if}
          </div>
        {:else if view === "drive"}
          <div class="head">
            <h1>Drive</h1>
            <span class="spacer"></span>
            <span class="note">Папка привязывается на узле: кнопка синхронизации в Drive</span>
          </div>
          <div class="section cards">
            {#if !connected}
              <div class="note-line">Проверка и синхронизация работают, когда узел подключён.</div>
            {/if}
            {#if driveSyncMessage}<div class="note-line" role="status">{driveSyncMessage}</div>{/if}
            {#each driveMounts as mount (driveKey(mount))}
              {@const key = driveKey(mount)}
              {@const plan = drivePlans[key]}
              <article class="card">
                <div class="card-head">
                  <div class="card-title">
                    <b>{mount.workspace_title}</b>
                    <small class="mono">{mount.local_path} · rev {mount.base_revision} · {mount.last_synced_at ? `синхр. ${mount.last_synced_at}` : "ещё не синхронизировалась"}</small>
                  </div>
                  {#if driveBusy === key}
                    <span class="tag acc">сравниваю…</span>
                  {:else if !plan}
                    <span class="tag">не проверено</span>
                  {:else if plan.conflicts.length}
                    <span class="tag bad">конфликтов: {plan.conflicts.length}</span>
                  {:else if plan.local_changes + plan.remote_changes}
                    <span class="tag warn">изменений: {plan.local_changes + plan.remote_changes}</span>
                  {:else}
                    <span class="tag acc">совпадает</span>
                  {/if}
                </div>
                <div class="card-row actions">
                  <button type="button" class="btn pri sm" disabled={driveBusy === key || !connected} on:click={() => requestDriveSync(mount)}>Синхронизировать…</button>
                  <button type="button" class="btn sm" disabled={driveBusy === key || !connected} on:click={() => checkDrive(mount)}>Проверить изменения</button>
                  <button type="button" class="btn sm" disabled={driveBusy === key} on:click={() => changeDriveFolder(mount)}>Папка…</button>
                  <button type="button" class="btn sm ghost bad" disabled={driveBusy === key} on:click={() => unbindDrive(mount)}>Отвязать</button>
                </div>
                {#if plan}
                  <div class="card-body">
                    <div class="stats">
                      <div class="stat"><b>{plan.local_changes}</b><span>изменено на этом устройстве</span></div>
                      <div class="stat"><b>{plan.remote_changes}</b><span>изменено на узле</span></div>
                      <div class="stat"><b>{plan.conflicts.length}</b><span>конфликтов</span></div>
                      <div class="stat"><b>{plan.head_revision}</b><span>ревизия узла</span></div>
                    </div>
                    {#if plan.changes.length + plan.conflicts.length}
                      <div class="changes">
                        {#each [...plan.conflicts, ...plan.changes] as change}
                          {@const label = changeLabel(change)}
                          <span class={label.side}>{label.text}</span><span>{change.relative_path}</span>
                        {/each}
                      </div>
                    {:else}
                      <div class="small muted">Папка и узел совпадают.</div>
                    {/if}
                  </div>
                {/if}
              </article>
            {:else}
              <article class="card">
                <div class="empty">Синхронизируемых папок пока нет. Откройте Drive на узле и нажмите кнопку синхронизации, чтобы выбрать локальную папку.</div>
              </article>
            {/each}
          </div>
        {:else if view === "node"}
          <div class="head">
            <h1>Узел</h1>
            <span class="spacer"></span>
            {#if mobile}<button type="button" class="btn" on:click={() => go("modules")}>{@html icon("modules")} Модули</button>{/if}
            {#if connected}<button type="button" class="btn pri" on:click={showNode}>{@html icon("open")} Открыть узел</button>{/if}
          </div>
          {#if connected}
            <div class="section cards">
              <article class="card">
                <div class="card-head">
                  <div class="card-title"><b>{host(connection.node_url)}</b><small class="mono">{connection.node_url}</small></div>
                  <span class="tag acc">{labels[connection.status]}</span>
                </div>
                <div class="card-body">
                  {#if connection.message}<div class="small">{connection.message}</div>{/if}
                  {#if mobile}
                    <div class="small muted">Узел открывается в отдельном WebView без доступа к командам приложения.</div>
                  {/if}
                  <dl class="kv">
                    <dt>Токен</dt><dd>в локальном зашифрованном хранилище</dd>
                    <dt>Тема</dt><dd>{themeId || "по умолчанию"} · меняется в шапке узла и в браузере</dd>
                  </dl>
                  <div class="row-actions">
                    {#if !mobile}<button type="button" class="btn sm" on:click={lock}>{@html icon("lock")} Заблокировать</button>{/if}
                    <button type="button" class="btn sm" on:click={disconnect}>Отключить узел</button>
                    <button type="button" class="btn sm ghost bad" on:click={resetVault}>Сбросить хранилище</button>
                  </div>
                </div>
              </article>
              <article class="card">
                <div class="card-head">
                  <div class="card-title"><b>Диагностика</b><small>Проверка соединения с узлом, токен не передаётся</small></div>
                  <button type="button" class="btn sm" on:click={runDiagnostics}>Запустить</button>
                </div>
                {#if diagnosticsOpen}<div class="card-body"><pre class="log" aria-live="polite">{diagnostics.join("\n")}</pre></div>{/if}
              </article>
            </div>
          {:else}
            <div class="connect">
              {#if vaultExists && connection.status !== "credentials_invalid"}
                <form class="form-card" on:submit|preventDefault={unlock} autocomplete="off">
                  <h2>Разблокировать хранилище</h2>
                  <div class="small muted">Сохранённый узел: <span class="mono">{connection.node_url}</span></div>
                  <label class="field">
                    Пароль локального хранилища
                    <input bind:value={vaultPassword} type="password" required disabled={submitting} autocomplete="off" />
                  </label>
                  {#if connection.message}<div class="note-line" data-status={connection.status}>{connection.message}</div>{/if}
                  <button class="btn pri" type="submit" disabled={submitting}>{submitting ? "Разблокировка…" : "Разблокировать"}</button>
                  <div class="two">
                    <button type="button" class="btn ghost" on:click={() => go("packages")}>Только офлайн</button>
                    <button type="button" class="btn ghost bad" on:click={resetVault} disabled={submitting}>Забыл пароль</button>
                  </div>
                </form>
              {:else}
                <form class="form-card" on:submit|preventDefault={connect} autocomplete="off">
                  <h2>Подключение к узлу</h2>
                  <label class="field">
                    Адрес узла
                    <input bind:value={nodeUrl} type="url" inputmode="url" placeholder="https://sanctum.example.net" required disabled={submitting} spellcheck="false" />
                  </label>
                  <label class="field">
                    Мастер-токен
                    <input bind:value={masterToken} type="password" placeholder="Вставьте токен доступа" required disabled={submitting} autocomplete="off" />
                  </label>
                  <div class="two">
                    <label class="field">
                      Пароль хранилища
                      <input
                        bind:value={vaultPassword}
                        type="password"
                        minlength="10"
                        placeholder="Минимум 10 символов"
                        required={!rememberWithoutPassword}
                        disabled={submitting || rememberWithoutPassword}
                        autocomplete="new-password"
                      />
                    </label>
                    <label class="field">
                      Повторите
                      <input
                        bind:value={vaultPasswordConfirmation}
                        type="password"
                        minlength="10"
                        required={!rememberWithoutPassword}
                        disabled={submitting || rememberWithoutPassword}
                        autocomplete="new-password"
                      />
                    </label>
                  </div>
                  {#if mobile}
                    <label class="check">
                      <input bind:checked={rememberWithoutPassword} type="checkbox" disabled={submitting} />
                      <span>Входить без пароля хранилища<small>Ключ хранится в защищённом Android Keystore этого устройства.</small></span>
                    </label>
                  {/if}
                  <label class="check">
                    <input bind:checked={allowInsecureHttp} type="checkbox" disabled={submitting} />
                    <span>Разрешить HTTP<small>Только в доверенной локальной сети: токен идёт без защиты TLS.</small></span>
                  </label>
                  {#if connection.message}<div class="note-line" data-status={connection.status}>{connection.message}</div>{/if}
                  <button class="btn pri" type="submit" disabled={submitting}>{submitting ? connectionProgress || "Проверка…" : "Подключиться"}</button>
                  <button class="btn ghost" type="button" on:click={runDiagnostics} disabled={submitting || !nodeUrl}>Диагностика соединения</button>
                  {#if diagnosticsOpen}<pre class="log" aria-live="polite">{diagnostics.join("\n")}</pre>{/if}
                </form>
              {/if}
              <div class="cards">
                <article class="card">
                  <div class="card-head">
                    <div class="card-title"><b>Без подключения доступно</b><small>офлайн-пакеты, импорт и модули</small></div>
                  </div>
                  {#each [...packages].sort((a, b) => b.added_at - a.added_at).slice(0, 4) as item (item.container_id)}
                    <div class="card-row">
                      <div class="card-title"><b>{packageTitle(item)}</b><small>{packageModule(item)} · {formatSize(item.file_size)}</small></div>
                      <button type="button" class="btn sm" on:click={() => openPackage(item)}>Открыть</button>
                    </div>
                  {/each}
                  <div class="card-row actions">
                    <button type="button" class="btn sm" on:click={() => go("packages")}>Все пакеты ({packages.length})</button>
                    {#each activeModules as module (module.id)}
                      {#if module.launch}
                        {@const launch = module.launch}
                        <button type="button" class="btn sm" on:click={() => runModule(module, launch.run)}>{launch.label}</button>
                      {/if}
                    {/each}
                  </div>
                </article>
                <article class="card">
                  <div class="card-body small muted">
                    Мастер-токен знает только ядро приложения: он лежит в локальном хранилище, зашифрованном Argon2id и XChaCha20-Poly1305. Пароль и ключ на диск не пишутся.
                  </div>
                </article>
              </div>
            </div>
          {/if}
        {/if}

        {#if view === "modules"}
          <div class="head">
            <h1>Модули</h1>
            <span class="spacer"></span>
            <button type="button" class="btn pri" disabled={moduleBusy !== ""} on:click={chooseModule}>{@html icon("plus")} Установить из файла</button>
          </div>
          <div class="section cards">
            {#each clientModules as module (module.id)}
              {@const on = enabledIds.has(module.id)}
              <article class="card">
                <div class="card-head">
                  {@html icon(module.id)}
                  <div class="card-title"><b>{module.title}</b><small>{module.description}</small></div>
                  {#if on}<button type="button" class="btn sm" on:click={() => go(module.id)}>Открыть</button>{/if}
                  <button type="button" class="btn sm" class:pri={!on} disabled={moduleBusy !== ""} on:click={() => switchModule(module.id, !on)}>
                    {on ? "Выключить" : "Включить"}
                  </button>
                </div>
              </article>
            {/each}
            {#each installedModules as module (module.id)}
              {@const on = enabledIds.has(module.id)}
              {@const info = module.installed}
              <article class="card">
                <div class="card-head">
                  {@html icon("modules")}
                  <div class="card-title">
                    <b>{info.title}</b>
                    <small>{info.broken ? "Файл модуля повреждён: установите его заново" : info.description}</small>
                  </div>
                  {#if !info.broken}
                    {#if on}<button type="button" class="btn sm" disabled={moduleBusy !== ""} on:click={() => openInstalled(module)}>Открыть</button>{/if}
                    <button type="button" class="btn sm" class:pri={!on} disabled={moduleBusy !== ""} on:click={() => switchModule(module.id, !on)}>
                      {on ? "Выключить" : "Включить"}
                    </button>
                  {/if}
                </div>
                <div class="card-row actions">
                  <div class="card-title">
                    <small>
                      {info.version ? `версия ${info.version}` : "версия неизвестна"}{info.permissions.length ? ` · доступов включено: ${info.granted.length} из ${info.permissions.length}` : ""}
                    </small>
                  </div>
                  <button
                    type="button"
                    class="btn sm ghost"
                    aria-expanded={moduleSettingsId === module.id}
                    on:click={() => (moduleSettingsId = moduleSettingsId === module.id ? "" : module.id)}
                  >
                    Настройки
                  </button>
                </div>
                {#if moduleSettingsId === module.id}
                  <div class="card-body">
                    {#each info.permissions as permission (permission)}
                      <label class="check">
                        <input
                          class="switch"
                          type="checkbox"
                          role="switch"
                          checked={info.granted.includes(permission)}
                          disabled={moduleBusy !== ""}
                          on:change={(event) => switchPermission(module.id, permission, event.currentTarget)}
                        />
                        <span>{permissionText[permission].title}<small>{permissionText[permission].detail}</small></span>
                      </label>
                    {:else}
                      {#if !info.broken}<div class="small muted">Модуль не просит никаких доступов.</div>{/if}
                    {/each}
                    {#if info.permissions.length}
                      <div class="small muted">Выключенный доступ перестаёт работать сразу. После обновления модуля всё снова выключено.</div>
                    {/if}
                    <div class="row-actions">
                      <button type="button" class="btn sm ghost" disabled={moduleBusy !== ""} on:click={() => removeModule(module, false)}>Удалить</button>
                      <button type="button" class="btn sm ghost bad" disabled={moduleBusy !== ""} on:click={() => removeModule(module, true)}>Удалить с данными</button>
                    </div>
                  </div>
                {/if}
              </article>
            {/each}
            <div class="small muted">Выключенный модуль не работает в фоне и не виден в меню. Его данные остаются на устройстве.</div>
          </div>
        {/if}

        <!-- Kept mounted while on, so a module goes on working from any section. -->
        {#each activeModules as module (module.id)}
          <div class:hidden={view !== module.id}>
            <svelte:component this={module.section} host={moduleHost} />
          </div>
        {/each}
      </main>

      {#if selected && view === "packages"}
        {@const item = selected}
        <aside class="inspector" aria-label="Свойства пакета">
          <div class="insp-head">
            <h2>{packageTitle(item)}</h2>
            <button type="button" class="close" aria-label="Закрыть свойства" on:click={() => (selectedId = "")}>{@html icon("close")}</button>
          </div>
          <div class="insp-block">
            <button type="button" class="btn pri" on:click={() => openPackage(item)}>
              {@html icon(item.is_sealed ? "lock" : "open")} {item.is_sealed ? "Открыть с паролем" : "Открыть"}
            </button>
            {#if item.is_sealed && item.is_unlocked}
              <button type="button" class="btn" on:click={() => forgetPackageKey(item)}>{@html icon("lock")} Забыть ключ пакета</button>
            {/if}
          </div>
          <form class="insp-block" on:submit|preventDefault={() => saveEditing(item)}>
            <h3>Название и группа</h3>
            <label class="field">
              Название
              <input bind:value={editName} maxlength="64" placeholder={item.package_title?.trim() || item.container_id.slice(0, 8)} />
            </label>
            <label class="field">
              Группа
              <input bind:value={editGroup} maxlength="64" list="package-groups" placeholder="Без группы" />
            </label>
            <button type="submit" class="btn sm" disabled={editBusy}>{editBusy ? "Сохранение…" : "Сохранить"}</button>
          </form>
          <div class="insp-block">
            <h3>Файл</h3>
            <button type="button" class="btn sm left" disabled={transferBusy !== ""} on:click={() => exportPackage(item, false)}>
              {@html icon("downloads")} {transferBusy === `copy:${item.container_id}` ? "Экспорт…" : mobile ? "Экспорт в Загрузки" : "Экспорт .nsp"}
            </button>
            {#if !item.is_sealed}
              <button type="button" class="btn sm left" disabled={transferBusy !== ""} on:click={() => exportPackage(item, true)}>
                {@html icon("lock")} {transferBusy === `seal:${item.container_id}` ? "Экспорт…" : "Экспорт с паролем"}
              </button>
            {/if}
            {#each activeModules as module (module.id)}
              {#if module.packageAction}
                {@const action = module.packageAction}
                <button type="button" class="btn sm left" on:click={() => runModule(module, () => showToast(action.run(packageTitle(item))))}>
                  {@html icon(module.id)} {action.label}
                </button>
              {/if}
            {/each}
            {#if canShortcut(item)}
              <button type="button" class="btn sm left" on:click={() => addModuleShortcut(item)}>Ярлык на рабочий стол</button>
            {/if}
            <button type="button" class="btn sm left bad" on:click={() => removePackage(item)}>Удалить с устройства</button>
          </div>
          <div class="insp-block">
            <h3>Сведения</h3>
            <dl class="kv">
              <dt>Модуль</dt><dd>{packageModule(item)}</dd>
              {#if item.node_origin}<dt>Узел</dt><dd>{host(item.node_origin)}</dd>{/if}
              {#if item.package_title}<dt>Исходное имя</dt><dd>{item.package_title}</dd>{/if}
              <dt>Защита</dt><dd>{item.is_sealed ? (item.is_unlocked ? "пароль, ключ сейчас в памяти" : "пароль") : "без пароля"}</dd>
              <dt>Размер</dt><dd>{formatSize(item.file_size)}</dd>
              <dt>Сохранён</dt><dd>{formatSavedAt(item.added_at)}</dd>
              {#if item.package_id}<dt>Пакет</dt><dd>{item.package_id}{item.package_revision != null ? ` · rev ${item.package_revision}` : ""}</dd>{/if}
              {#if item.root_url}<dt>Корень</dt><dd>{item.root_url}</dd>{/if}
              <dt>Контейнер</dt>
              <dd>{item.container_id} <button type="button" class="link" on:click={() => copyId(item.container_id)}>копировать</button></dd>
              <dt>Файл</dt><dd>{item.file_path}</dd>
            </dl>
          </div>
        </aside>
      {/if}
    </div>
  {/if}

  <footer class="status">
    <span><i class="dot" class:on={connected} class:warn={connection.status === "vault_locked"}></i>{labels[connection.status]}{connection.node_url ? ` · ${host(connection.node_url)}` : ""}</span>
    <span>пакетов {packages.length} · {formatSize(totalSize)}</span>
    {#each activeModules as module (module.id)}
      {@const line = $moduleStatus[module.id].line}
      {#if line}<span>{line}</span>{/if}
    {/each}
    <span>Drive {driveMounts.length ? `${driveMounts.length} ${plural(driveMounts.length, "папка", "папки", "папок")}` : "без папок"}{driveChanged ? `, с изменениями ${driveChanged}` : ""}</span>
    <span class="right">тема узла {themeId || "по умолчанию"}</span>
  </footer>

  <nav class="tabs" aria-label="Разделы" style:--tabs={tabOrder.length}>
    {#each tabOrder as key}
      <button type="button" class:on={view === key} on:click={() => go(key)}>
        {@html icon(key)}
        {clientModules.find((module) => module.id === key)?.shortTitle ?? views[key]}
        {#if key === "downloads" && downloading}<span class="badge">{Math.round(downloading.progress * 100)}</span>
        {:else if key === "drive" && driveChanged}<span class="badge">{driveChanged}</span>
        {:else if $moduleStatus[key]?.tabBadge}<span class="badge">{$moduleStatus[key].tabBadge}</span>
        {:else if key === "node" && !connected}<span class="badge">!</span>{/if}
      </button>
    {/each}
  </nav>
</div>

<datalist id="package-groups">
  {#each groupNames as name}<option value={name}></option>{/each}
</datalist>

{#if toast}
  <div class="toast" role="status">{toast}</div>
{/if}

{#if paletteOpen}
  <div class="scrim top-aligned" role="presentation" on:click={(event) => event.target === event.currentTarget && (paletteOpen = false)}>
    <div class="dialog palette" role="dialog" aria-modal="true" aria-label="Команды">
      <input bind:this={paletteInput} bind:value={paletteQuery} on:input={() => (paletteIndex = 0)} placeholder="Пакет, раздел, группа или команда" aria-label="Поиск команд" />
      <ul>
        {#each paletteMatches as command, index}
          <li>
            <button type="button" class:on={index === paletteIndex} on:click={() => runPalette(index)} on:mousemove={() => (paletteIndex = index)}>
              <span class="ellipsis">{command.label}</span><small>{command.hint}</small>
            </button>
          </li>
        {:else}
          <li class="empty">Ничего не нашлось</li>
        {/each}
      </ul>
    </div>
  </div>
{/if}

{#if dialog}
  <div class="scrim" role="presentation" on:click={(event) => event.target === event.currentTarget && closeDialog()}>
    <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="dialog-title">
    <form class="contents" on:submit|preventDefault={submitDialog}>
      <header>
        <div><h2 id="dialog-title">{dialog.title}</h2>{#if dialog.text}<p>{dialog.text}</p>{/if}</div>
      </header>
      {#if dialog.input || dialogError}
        <div class="dialog-body">
          {#if dialog.input}
            <label class="field">
              {dialog.input.label}
              <input bind:this={dialogInput} bind:value={dialogValue} placeholder={dialog.input.placeholder ?? ""} maxlength={dialog.input.maxlength ?? 256} list={dialog.input.list ? "dialog-list" : undefined} autocomplete="off" />
            </label>
            {#if dialog.input.list}<datalist id="dialog-list">{#each dialog.input.list as option}<option value={option}></option>{/each}</datalist>{/if}
          {/if}
          {#if dialogError}<div class="alert" role="alert">{dialogError}</div>{/if}
        </div>
      {/if}
      <footer>
        <button type="button" class="btn ghost" disabled={dialogBusy} on:click={closeDialog}>Отмена</button>
        <button type="submit" class="btn" class:pri={!dialog.danger} class:bad={dialog.danger} disabled={dialogBusy}>{dialogBusy ? "Секунду…" : dialog.ok}</button>
      </footer>
    </form>
    </div>
  </div>
{/if}

{#if shortcutTarget}
  {@const shortcutPackages = offlineShortcutPackages(shortcutTarget)}
  <div class="scrim" role="presentation">
    <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="shortcut-title">
      <header>
        <div>
          <h2 id="shortcut-title">{shortcutTarget.moduleTitle || shortcutTarget.moduleId}</h2>
          <p>Ярлык · {host(shortcutTarget.nodeOrigin)}</p>
        </div>
        <button type="button" class="close" aria-label="Закрыть" on:click={closeShortcut}>{@html icon("close")}</button>
      </header>
      {#if shortcutMode === "unlock"}
        <form class="dialog-body" on:submit|preventDefault={unlockShortcutTarget} autocomplete="off">
          <p class="small">Для онлайн-входа в исходный узел разблокируйте сохранённый мастер-токен.</p>
          <label class="field">
            Пароль локального хранилища
            <input bind:value={shortcutPassword} type="password" required disabled={shortcutBusy} autocomplete="off" />
          </label>
          {#if shortcutError}<div class="alert" role="alert">{shortcutError}</div>{/if}
          <button class="btn pri" type="submit" disabled={shortcutBusy}>{shortcutBusy ? "Проверка узла…" : "Открыть онлайн"}</button>
          <button class="btn ghost" type="button" on:click={() => (shortcutMode = "offline")}>Выбрать офлайн-версию</button>
        </form>
      {:else}
        <div class="dialog-body">
          <p class="small">Онлайн-сессии для исходного узла нет. Выберите сохранённую версию этого модуля.</p>
          {#if shortcutError}<div class="alert" role="alert">{shortcutError}</div>{/if}
          {#each shortcutPackages as candidate (candidate.container_id)}
            <button type="button" class="option" disabled={shortcutBusy} on:click={() => openShortcutOffline(candidate)}>
              <span><b>{packageTitle(candidate)}</b><small>{packageSubtitle(candidate)}</small></span>
              <span class="right"><b>{formatSize(candidate.file_size)}</b><small>{formatSavedAt(candidate.added_at)}</small></span>
            </button>
          {:else}
            <div class="note-line">На устройстве нет готовых офлайн-версий этого модуля.</div>
          {/each}
          {#if shortcutMatchesConnection(shortcutTarget) && connection.status === "vault_locked"}
            <button class="btn ghost" type="button" on:click={() => (shortcutMode = "unlock")}>Попробовать онлайн</button>
          {/if}
        </div>
      {/if}
    </div>
  </div>
{/if}

{#if pendingDriveBind}
  <div class="scrim" role="presentation" on:click={(event) => event.target === event.currentTarget && (pendingDriveBind = null)}>
    <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="drive-bind-title">
    <form class="contents" on:submit|preventDefault={submitDriveBind}>
      <header>
        <div><h2 id="drive-bind-title">Привязать «{pendingDriveBind.workspaceTitle}»</h2><p>Узел просит выбрать локальную папку для этого workspace.</p></div>
        <button type="button" class="close" aria-label="Закрыть" on:click={() => (pendingDriveBind = null)}>{@html icon("close")}</button>
      </header>
      <div class="dialog-body">
        <label class="field">
          Локальная папка
          <input bind:value={driveBindPath} placeholder={mobile ? "Папка в хранилище приложения" : "/home/user/Projects"} required autocomplete="off" />
        </label>
        <p class="small muted">Если папки нет, она будет создана. После привязки сразу откроется синхронизация.</p>
        {#if driveBindError}<div class="alert" role="alert">{driveBindError}</div>{/if}
      </div>
      <footer>
        <button type="button" class="btn ghost" on:click={() => (pendingDriveBind = null)}>Отмена</button>
        <button type="submit" class="btn pri" disabled={driveBindBusy}>{driveBindBusy ? "Проверка…" : "Привязать и синхронизировать"}</button>
      </footer>
    </form>
    </div>
  </div>
{/if}

{#if mirrorMount && drivePlans[driveKey(mirrorMount)]}
  {@const mount = mirrorMount}
  {@const mirrorKey = driveKey(mount)}
  {@const mirrorPlan = drivePlans[mirrorKey]}
  {@const preview = mirrorDirection === "pc_to_server" ? mirrorPlan.mirror_pc_to_server : mirrorPlan.mirror_server_to_pc}
  <div class="scrim" role="presentation">
    <div class="dialog wide" role="dialog" aria-modal="true" aria-labelledby="drive-mirror-title">
      <header>
        <div>
          <h2 id="drive-mirror-title">Синхронизация «{mount.workspace_title}»</h2>
          <p class="mono">{mount.local_path} · ревизия узла {mirrorPlan.head_revision}</p>
        </div>
        <button type="button" class="close" aria-label="Закрыть" on:click={() => (mirrorMount = null)}>{@html icon("close")}</button>
      </header>
      <div class="dialog-body">
        <p class="small">
          С прошлой синхронизации изменено на этом устройстве: {mirrorPlan.local_changes}, на узле: {mirrorPlan.remote_changes}. Сравниваются содержимое и ревизии, а не часы устройств.
        </p>
        <p class="small accent">
          {#if mirrorPlan.local_changes > mirrorPlan.remote_changes}На этом устройстве изменений больше: предлагаю сделать узел копией папки.
          {:else if mirrorPlan.remote_changes > mirrorPlan.local_changes}На узле изменений больше: предлагаю сделать папку копией узла.
          {:else if mirrorPlan.local_changes > 0}Изменения есть с обеих сторон: выберите источник.
          {:else}Изменений не найдено.{/if}
        </p>
        <label class="option" class:chosen={mirrorDirection === "server_to_pc"}>
          <input type="radio" name="drive-mirror-direction" bind:group={mirrorDirection} value="server_to_pc" />
          <span><b>С узла на это устройство</b><small>Локальная папка станет точной копией узла</small></span>
        </label>
        <label class="option" class:chosen={mirrorDirection === "pc_to_server"}>
          <input type="radio" name="drive-mirror-direction" bind:group={mirrorDirection} value="pc_to_server" />
          <span><b>С этого устройства на узел</b><small>Drive на узле станет точной копией папки</small></span>
        </label>
        <div class="stats">
          <div class="stat"><b>{preview.files_to_copy}</b><span>скопировать файлов</span></div>
          <div class="stat"><b>{preview.folders_to_create}</b><span>создать папок</span></div>
          <div class="stat"><b>{preview.files_to_replace + preview.folders_to_replace}</b><span>заменить</span></div>
          <div class="stat"><b>{preview.files_to_delete + preview.folders_to_delete}</b><span>удалить</span></div>
        </div>
        {#if previewDestructive(preview) > 0}
          <div class="alert">Заменённые и отсутствующие в источнике данные на стороне-получателе удалятся без конфликтной копии: {previewDestructive(preview)}.</div>
        {/if}
        {#if previewWork(preview) === 0}<div class="note-line">Выбранная сторона уже совпадает с целевой.</div>{/if}
        {#if mirrorError}<div class="alert" role="alert">{mirrorError}</div>{/if}
      </div>
      <footer>
        <button type="button" class="btn ghost" on:click={() => changeDriveFolder(mount)}>Сменить папку</button>
        <span class="spacer"></span>
        <button type="button" class="btn ghost" on:click={() => (mirrorMount = null)}>Отмена</button>
        <button type="button" class="btn pri" disabled={driveBusy === mirrorKey || !mirrorDirection || previewWork(preview) === 0} on:click={() => mirrorDirection && syncDrive(mount, mirrorDirection)}>
          {driveBusy === mirrorKey ? "Копирование…" : "Подтвердить"}
        </button>
      </footer>
    </div>
  </div>
{/if}

{#if passphraseOverlay}
  <PassphrasePrompt standalone={false} />
{/if}
