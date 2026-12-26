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
    listPermissions,
    permissionGroups,
    setModuleEnabled,
    setModulePermission,
    uninstallModule,
    type InstalledModule,
    type ModuleOffer,
    type AskedPermission,
    type PermissionInfo,
  } from "./modules";
  import type { ClientModule, ModuleHost, ModuleStatus } from "./modules/types";
  import {
    bootstrap,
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
    openTabs as readOpenTabs,
    focusTab,
    showTabs,
    closeTab,
    chromeAction,
    type OpenTab,
    type TabListing,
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
    type ImportNspResult,
    type ModuleShortcutTarget,
    type NodeTheme,
    type NspPackage,
  } from "./lib/api";

  import { lang, switchLanguage, t, tm } from "./lib/i18n";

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
  let nodeUrl = "";
  let masterToken = "";
  let vaultPassword = "";
  let vaultPasswordConfirmation = "";
  let vaultExists = false;
  let allowInsecureHttp = false;
  let rememberWithoutPassword = false;
  let loading = true;
  let mobile = false;
  /** What is open in tabs, to come back to. */
  let tabs: OpenTab[] = [];
  /** Desktop: the tab in front. The shell is then only the strip over it. */
  let activeTab: number | null = null;
  $: frontTab = tabs.find((tab) => tab.id === activeTab);
  const tabKinds: Record<string, string> = { node: "Узел", package: "Пакет", module: "Модуль" };
  const kindOf = (tab: OpenTab) => $t(tabKinds[tab.kind] ?? tab.kind);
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
    node: "Узел",
    modules: "Модули",
    ...Object.fromEntries(clientModules.map((module) => [module.id, module.title])),
  };
  const icons: Record<string, string> = {
    packages: '<path d="M3 7l9-4 9 4v10l-9 4-9-4z"/><path d="M3 7l9 4 9-4M12 11v10"/>',
    downloads: '<path d="M12 3v12m-5-5l5 5 5-5M4 21h16"/>',
    modules: '<rect x="4" y="4" width="7" height="7" rx="1"/><rect x="4" y="13" width="7" height="7" rx="1"/><rect x="13" y="13" width="7" height="7" rx="1"/><path d="M16.5 4v7M13 7.5h7"/>',
    ...Object.fromEntries(clientModules.map((module) => [module.id, module.icon])),
    node: '<rect x="3" y="4" width="18" height="7" rx="1"/><rect x="3" y="13" width="18" height="7" rx="1"/><path d="M7 7.5h.01M7 16.5h.01"/>',
    search: '<circle cx="11" cy="11" r="7"/><path d="M20 20l-4-4"/>',
    lock: '<rect x="5" y="11" width="14" height="10" rx="1"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>',
    close: '<path d="M6 6l12 12M18 6L6 18"/>',
    open: '<path d="M14 4h6v6M20 4l-9 9M18 14v6H4V6h6"/>',
    chevron: '<path d="m9 6 6 6-6 6"/>',
    plus: '<path d="M12 5v14M5 12h14"/>',
    edit: '<path d="M4 20h4L19 9l-4-4L4 16z"/>',
  };

  async function initialize() {
    try {
      const [state, mobilePlatform] = await Promise.all([bootstrap(), isMobile()]);
      connection = state.connection;
      await reloadModules();
      packages = await listNspPackages();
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
    const unlistenTabs = listen<TabListing>("tabs-changed", (event) => {
      tabs = event.payload.tabs;
      activeTab = event.payload.active;
    });
    const unlistenLibrary = listen("library-updated", () => {
      void reloadPackages();
    });
    const unlistenDownload = listen<DownloadState>("download-status", (event) => {
      downloadStatus = event.payload;
      if (event.payload.status !== "downloading") {
        downloadLog = [{ ...event.payload, at: Date.now() }, ...downloadLog].slice(0, 30);
        showToast($tm(event.payload.message));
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
    const unlistenDriveNeeded = listen<string>("drive-module-needed", (event) => {
      view = "modules";
      error = $t("Узел просит открыть Drive. Установите модуль Drive из файла или включите его. ({url})", { url: event.payload });
    });
    const handleDownloadRequest = (event: Event) => {
      const manifestUrl = (event as CustomEvent<unknown>).detail;
      if (typeof manifestUrl !== "string") return;
      void downloadPackage(manifestUrl)
        .then((queued) => {
          if (!queued) showToast($t("Этот пакет уже загружается"));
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
    const handleTabs = () => {
      tabs = readOpenTabs();
    };
    window.addEventListener("netsanctum-tabs", handleTabs);
    void initialize();
    return () => {
      for (const stop of [
        unlisten,
        unlistenLibrary,
        unlistenTabs,
        unlistenDownload,
        unlistenPromptOpen,
        unlistenPromptClose,
        unlistenConnection,
        unlistenTheme,
        unlistenDriveNeeded,
      ]) {
        void stop.then((off) => off());
      }
      window.removeEventListener("netsanctum-download-request", handleDownloadRequest);
      window.removeEventListener("netsanctum-open-shortcut", handleShortcut);
      window.removeEventListener("netsanctum-incoming-nsp", handleIncomingNsp);
      window.removeEventListener("netsanctum-tabs", handleTabs);
    };
  });

  // ---------- general ----------

  function go(next: View) {
    view = next;
    refreshModules();
    paletteOpen = false;
    if (next === "packages") groupFilter = "*";
  }

  async function changeLanguage() {
    try {
      await switchLanguage();
    } catch (cause) {
      error = describeError(cause);
    }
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
    if (cause instanceof Error) return $tm(cause.message);
    if (typeof cause === "string") return $tm(cause);
    if (cause && typeof cause === "object" && "message" in cause && typeof (cause as { message: unknown }).message === "string") {
      return $tm((cause as { message: string }).message);
    }
    return $t("Не удалось выполнить операцию.");
  }

  // Reactive, so that what is on the screen follows the language.
  $: formatSize = (bytes: number): string => {
    if (bytes < 1024) return `${bytes} ${$t("Б")}`;
    if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} ${$t("КБ")}`;
    if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} ${$t("МБ")}`;
    return `${(bytes / 1024 ** 3).toFixed(1)} ${$t("ГБ")}`;
  };

  $: formatSavedAt = (value: number): string => {
    if (!Number.isFinite(value)) return String(value);
    return new Date(value * 1000).toLocaleString($lang === "en" ? "en-GB" : "ru", {
      day: "numeric",
      month: "short",
      hour: "2-digit",
      minute: "2-digit",
    });
  };

  $: formatTime = (ms: number): string => {
    return new Date(ms).toLocaleTimeString($lang === "en" ? "en-GB" : "ru", { hour: "2-digit", minute: "2-digit" });
  };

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
      error = $t("Пароли локального хранилища не совпадают.");
      return;
    }
    connectionProgress = $t("Проверяем доступ к узлу…");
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
    diagnostics = [$t("Диагностика запущена…")];
    try {
      diagnostics = await diagnoseNode(nodeUrl, allowInsecureHttp);
    } catch (cause) {
      diagnostics = [$t("Диагностика не выполнена: {error}", { error: describeError(cause) })];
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
      showToast($t("Хранилище заблокировано"));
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
      title: $t("Отключить узел?"),
      text: $t("Токен и сохранённый адрес удалятся с устройства. Офлайн-пакеты останутся."),
      ok: $t("Отключить"),
      danger: true,
      run: async () => {
        connection = await disconnectNode();
        forgetLocalNode();
      },
    });
  }

  function newNodeTab() {
    void openNodeModule("/", true).catch((cause) => (error = describeError(cause)));
  }

  function resetVault() {
    void ask({
      title: $t("Сбросить хранилище?"),
      text: $t("Сохранённый узел и токен сотрутся, подключиться можно будет заново с токеном. Скачанные пакеты останутся на устройстве."),
      ok: $t("Сбросить"),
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
  $: activeModules = clientModules.filter((module) => enabledIds.has(module.id));
  $: tabOrder = ["packages", "downloads", ...activeModules.map((module) => module.id), ...(installedModules.length ? ["modules"] : []), "node"];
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
    if (sort === "name") result.sort((a, b) => packageTitle(a).localeCompare(packageTitle(b), $lang));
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
      showToast($t("Сохранено"));
    } catch (cause) {
      error = describeError(cause);
    } finally {
      editBusy = false;
    }
  }

  function renameGroup(from: string) {
    void ask({
      title: $t("Переименовать группу"),
      text: $t("Новое имя получат все пакеты группы. Имя существующей группы объединит их."),
      ok: $t("Переименовать"),
      input: { label: $t("Имя группы"), value: from, list: groupNames, maxlength: 64 },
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
      title: $t(plural(items.length, $t("Группа для {n} пакета"), $t("Группа для {n} пакетов"), $t("Группа для {n} пакетов")), { n: items.length }),
      ok: $t("Переместить"),
      input: { label: $t("Группа"), value: "", placeholder: $t("Пусто: без группы"), list: groupNames, maxlength: 64 },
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
      title: $t(plural(items.length, $t("Удалить {n} пакет?"), $t("Удалить {n} пакета?"), $t("Удалить {n} пакетов?")), { n: items.length }),
      text: $t("Файлы пакетов сотрутся с этого устройства. На узле они останутся."),
      ok: $t("Удалить"),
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
        showToast($t("Экспортировано: {what}", { what: items.length }));
        return;
      }
      const folder = await pickFile({ directory: true, multiple: false, title: $t("Папка для экспорта") });
      if (typeof folder !== "string") return;
      const separator = folder.includes("\\") && !folder.includes("/") ? "\\" : "/";
      const used = new Set<string>();
      for (const item of items) {
        let name = exportFileName(item);
        if (used.has(name)) name = name.replace(/\.nsp$/, ` ${item.container_id.slice(0, 6)}.nsp`);
        used.add(name);
        await exportNspPackage(item.container_id, `${folder.replace(/[\\/]+$/, "")}${separator}${name}`, false);
      }
      showToast($t("Экспортировано в {folder}: {n}", { folder, n: items.length }));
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
      showToast($t("Ключ пакета забыт"));
    } catch (cause) {
      error = describeError(cause);
    }
  }

  function importNotice(result: ImportNspResult): string {
    return result.status === "already_present"
      ? $t("«{title}» уже есть в библиотеке.", { title: packageTitle(result.package) })
      : $t("Добавлено: «{title}».", { title: packageTitle(result.package) });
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
          title: $t("Импортировать офлайн-пакет"),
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
        if (location) showToast($t("Экспортировано: {what}", { what: location }));
        return;
      }
      const destination = await pickSavePath({
        title: seal ? $t("Экспортировать копию с паролем") : $t("Экспортировать пакет"),
        defaultPath: exportFileName(item),
        filters: [{ name: "NetSanctum package", extensions: ["nsp"] }],
      });
      if (!destination) return;
      if (await exportNspPackage(item.container_id, destination, seal)) showToast($t("Экспортировано: {what}", { what: destination }));
    } catch (cause) {
      error = describeError(cause);
    } finally {
      transferBusy = "";
    }
  }

  function removePackage(item: NspPackage) {
    void ask({
      title: $t("Удалить «{title}»?", { title: packageTitle(item) }),
      text: $t("Файл пакета сотрётся с этого устройства. На узле он останется."),
      ok: $t("Удалить"),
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
      title: $t("Ярлык на рабочий стол"),
      text: $t("Ярлык откроет модуль на узле, а без связи предложит офлайн-версию."),
      ok: $t("Создать"),
      input: { label: $t("Название ярлыка"), value: `${module_title} · ${host(node_origin)}`, maxlength: 64 },
      run: async (value) => {
        const name = value.trim();
        if (!name) throw new Error($t("Введите название ярлыка."));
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
      showToast($t("ID скопирован"));
    } catch {
      showToast($t("Копирование недоступно"));
    }
  }

  // ---------- modules ----------

  function runModule(module: ClientModule, run: () => void) {
    run();
    go(module.id);
  }

  /** All there are, from the core. */
  let permissions: PermissionInfo[] = [];

  /** The module whose permissions are unfolded. */
  let openedModule = "";

  function toggleDetails(id: string) {
    openedModule = openedModule === id ? "" : id;
    refreshModules();
  }

  /** What a module asks for, in the order of the standard. */
  function askedByGroup(asked: AskedPermission[], standard: PermissionInfo[]) {
    return Object.entries(permissionGroups)
      .map(([id, title]) => ({
        id,
        title,
        items: standard
          .filter((about) => about.group === id)
          .flatMap((about) => asked.filter((one) => one.id === about.id).map((one) => ({ about, asked: one }))),
      }))
      .filter((group) => group.items.length > 0);
  }

  // The times of the last use move on while a module is open.
  function refreshModules() {
    if (view === "modules" && !moduleBusy) void reloadModules().catch(() => {});
  }

  async function reloadModules() {
    if (permissions.length === 0) permissions = await listPermissions();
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

  async function toggleModule(id: string, input: HTMLInputElement) {
    await switchModule(id, input.checked);
    input.checked = enabledIds.has(id);
  }

  // The switch shows what the core answers, so a refused change springs back.
  async function switchPermission(id: string, permission: string, input: HTMLInputElement) {
    await withModule(id, () => setModulePermission(id, permission, input.checked));
    await reloadModules().catch((cause) => (error = describeError(cause)));
    input.checked = installedModules.some((module) => module.id === id && module.installed.permissions.some((asked) => asked.id === permission && asked.granted));
  }

  const openInstalled = (module: InstalledModule) => withModule(module.id, () => openModule(module.id));

  const chooseModule = () =>
    withModule("*", async () => {
      let path: string | null = null;
      if (!mobile) {
        const picked = await pickFile({
          multiple: false,
          directory: false,
          title: $t("Установить модуль"),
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
    const wants = permissions
      .filter((about) => about.id in offer.permissions)
      .map((about) => `• ${$t(about.title)}${about.danger ? ` (${$t("опасное")})` : ""}: ${offer.permissions[about.id]}`)
      .join("\n");
    return ask({
      title: update ? $t("Обновить «{title}»?", { title: offer.title }) : $t("Установить «{title}»?", { title: offer.title }),
      text: [
        offer.description,
        update ? $t("Версия {from} → {to}. Данные модуля сохранятся.", { from: offer.installed_version || "?", to: offer.version }) : $t("Версия {to}.", { to: offer.version }),
        wants
          ? `${$t("Просит разрешения:")}\n${wants}\n${update ? $t("После обновления все снова выключены: включить можно в разделе «Модули».") : $t("Сейчас все выключены: включить можно в разделе «Модули».")}`
          : $t("Разрешений не просит."),
        $t("Клиент не проверяет, кто автор: ставьте только модули, которым доверяете."),
      ]
        .filter(Boolean)
        .join("\n"),
      ok: update ? $t("Обновить") : $t("Установить"),
      run: async () => {
        await answerModuleOffer(offer.id, true);
        openedModule = offer.id;
        await reloadModules();
        showToast(update ? $t("«{title}» обновлён", { title: offer.title }) : $t("«{title}» установлен", { title: offer.title }));
      },
      cancel: () => void answerModuleOffer(offer.id, false),
    });
  }

  function removeModule(module: InstalledModule, withData: boolean) {
    void ask({
      title: $t("Удалить «{title}»?", { title: module.installed.title }),
      text: withData
        ? $t("Модуль и всё, что он сохранил на этом устройстве, будут удалены безвозвратно.")
        : $t("Данные модуля останутся на устройстве и вернутся, если установить его снова."),
      ok: $t("Удалить"),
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
        shortcutError = $t("Сохранённая онлайн-сессия больше не действует.");
      } catch (cause) {
        shortcutError = $t("Онлайн-версия недоступна: {error}", { error: describeError(cause) });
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
        shortcutError = (connection.message && $tm(connection.message)) || $t("Исходный узел сейчас недоступен.");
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
      label: $t("Перейти: {name}", { name: $t(views[key]) }),
      hint: $t("раздел"),
      run: () => go(key),
    }));
    for (const module of installedModules) {
      if (enabledIds.has(module.id) && !module.installed.broken) {
        list.push({ label: $t("Открыть: {name}", { name: module.installed.title }), hint: $t("модуль"), run: () => void openInstalled(module) });
      }
    }
    list.push({ label: $t("Импорт .nsp"), hint: $t("действие"), run: () => void importPackage() });
    if (connected) list.push({ label: $t("Открыть узел"), hint: $t("действие"), run: () => void showNode() });
    else list.push({ label: vaultExists ? $t("Разблокировать хранилище") : $t("Подключиться к узлу"), hint: $t("действие"), run: () => go("node") });
    if (connected && !mobile) list.push({ label: $t("Заблокировать хранилище"), hint: $t("действие"), run: () => void lock() });
    for (const module of activeModules) {
      for (const action of module.commands?.() ?? []) {
        list.push({ label: $t(action.label), hint: $t("действие"), run: () => runModule(module, action.run) });
      }
    }
    for (const group of groupNames) {
      list.push({ label: $t("Группа: {name}", { name: group }), hint: $t("фильтр"), run: () => selectGroup(group) });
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
    // The same keys as in a page (`window_chrome::TAB_KEYS_SCRIPT`).
    if (!mobile && (event.ctrlKey || event.metaKey) && !event.altKey && tabs.length > 0) {
      const key = event.key;
      const action =
        key === "Tab" ? (event.shiftKey ? "previous-tab" : "next-tab")
        : key === "PageDown" ? "next-tab"
        : key === "PageUp" ? "previous-tab"
        : /^[1-9]$/.test(key) ? `tab-${key}`
        : (key === "w" || key === "W") && activeTab !== null ? "close-tab"
        : "";
      if (action) {
        event.preventDefault();
        void chromeAction(action);
        return;
      }
    }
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
      else if (selectedId) selectedId = "";
      return;
    }
    const target = event.target as HTMLElement | null;
    if (dialog || shortcutTarget) return;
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

{#if !mobile && frontTab}
  <!-- Over a page the shell is only this strip: the page is below it. -->
  <div class="tab-strip" role="tablist" aria-label={$t("Открытые вкладки")}>
    <button type="button" class="tool" title={$t("Домой")} aria-label={$t("Домой")} on:click={() => void chromeAction("home")}>NC</button>
    <button type="button" class="tool" title={$t("Назад")} aria-label={$t("Назад")} on:click={() => void chromeAction("back")}>←</button>
    <div class="strip-tabs">
      {#each tabs as tab (tab.id)}
        <div class="strip-tab" class:on={tab.id === activeTab} role="tab" aria-selected={tab.id === activeTab} title="{kindOf(tab)}: {tab.title}">
          <button type="button" class="name" on:click={() => void focusTab(tab.id)} on:auxclick={(event) => event.button === 1 && void closeTab(tab.id)}>
            <i class="kind {tab.kind}"></i>{tab.title}
          </button>
          <button type="button" class="x" title={$t("Закрыть вкладку")} aria-label={$t("Закрыть вкладку")} on:click={() => void closeTab(tab.id)}>×</button>
        </div>
      {/each}
      <button type="button" class="tool plus" title={$t("Новая вкладка")} aria-label={$t("Новая вкладка")} on:click={() => void chromeAction("new-tab")}>+</button>
    </div>
    <div class="grow" data-tauri-drag-region on:dblclick={() => appWindow.toggleMaximize()}></div>
    {#if frontTab.kind === "package"}
      <button type="button" class="tool" title={$t("Забыть ключи sealed-пакетов")} on:click={() => void chromeAction("lock-sealed")}>LOCK</button>
    {/if}
    <div class="win">
      <button type="button" title={$t("Свернуть")} aria-label={$t("Свернуть")} on:click={() => appWindow.minimize()}>−</button>
      <button type="button" title={$t("Развернуть")} aria-label={$t("Развернуть")} on:click={() => appWindow.toggleMaximize()}>□</button>
      <button type="button" class="hide" title={$t("Скрыть в трей")} aria-label={$t("Скрыть в трей")} on:click={() => hideToTray()}>×</button>
    </div>
  </div>
{/if}

<div class="shell" class:mobile>
  <header class="top" data-tauri-drag-region>
    {#if !mobile}
      <button type="button" class="seg" title={$t("Назад")} aria-label={$t("Назад")} on:click={() => navigateBack()}>←</button>
    {/if}
    <button type="button" class="seg brand" title={$t("Главная")} on:click={() => (mobile ? go("packages") : showHome())}>NC</button>
    <div class="seg crumb" data-tauri-drag-region>
      {connected ? host(connection.node_url) : $t("офлайн")} / <b>{$t(views[view] ?? "")}</b>
    </div>
    <div class="grow" data-tauri-drag-region></div>
    {#if downloading}
      <button type="button" class="seg accent" on:click={() => go("downloads")}>
        {@html icon("downloads")}{Math.round(downloading.progress * 100)}%
      </button>
    {/if}
    <button type="button" class="cmd" on:click={openPalette}>
      {@html icon("search")}<span>{$t("Пакеты, разделы, команды")}</span><kbd>Ctrl K</kbd>
    </button>
    <button type="button" class="seg lang" title={$t("Сменить язык")} aria-label={$t("Сменить язык")} on:click={changeLanguage}>{$lang.toUpperCase()}</button>
    {#if !mobile}
      <div class="win">
        <button type="button" title={$t("Свернуть")} aria-label={$t("Свернуть")} on:click={() => appWindow.minimize()}>−</button>
        <button type="button" title={$t("Развернуть")} aria-label={$t("Развернуть")} on:click={() => appWindow.toggleMaximize()}>□</button>
        <button type="button" class="hide" title={$t("Скрыть в трей")} aria-label={$t("Скрыть в трей")} on:click={() => hideToTray()}>×</button>
      </div>
    {/if}
  </header>

  {#if loading}
    <div class="loading" aria-live="polite">{$t("Проверяю локальное хранилище и соединение…")}</div>
  {:else}
    <div class="body">
      <aside class="rail" aria-label={$t("Навигация")}>
        <div class="node-card">
          <div class="node-name">
            <i class="dot" class:on={connected} class:warn={connection.status === "vault_locked" || connection.status === "unreachable"}></i>
            <span>{connection.node_url ? host(connection.node_url) : $t("Узел не выбран")}</span>
          </div>
          <div class="small muted">{$t(labels[connection.status])}</div>
          {#if connected}
            <div class="node-actions">
              <button type="button" class="btn pri sm" on:click={showNode}>{@html icon("open")} {$t("Открыть узел")}</button>
              {#if !mobile}
                <button type="button" class="btn sm" title={$t("Заблокировать хранилище")} aria-label={$t("Заблокировать хранилище")} on:click={lock}>
                  {@html icon("lock")}
                </button>
              {/if}
            </div>
          {:else}
            <button type="button" class="btn pri sm" on:click={() => go("node")}>
              {vaultExists && connection.status !== "credentials_invalid" ? $t("Разблокировать") : $t("Подключиться")}
            </button>
          {/if}
        </div>

        <nav class="nav">
          <button type="button" class:on={view === "packages" && groupFilter === "*"} on:click={() => selectGroup("*")}>
            {@html icon("packages")} {$t("Пакеты")} <span class="count">{packages.length}</span>
          </button>
          {#each groupNames as group (group)}
            <div class="group-item">
              <button type="button" class="sub" class:on={view === "packages" && groupFilter === group} on:click={() => selectGroup(group)}>
                <span class="ellipsis">{group}</span>
                <span class="count">{packages.filter((item) => packageGroup(item) === group).length}</span>
              </button>
              <button type="button" class="rename" title={$t("Переименовать группу")} aria-label={$t("Переименовать группу {name}", { name: group })} on:click={() => renameGroup(group)}>
                {@html icon("edit")}
              </button>
            </div>
          {/each}
          {#if groupNames.length > 0 && ungroupedCount > 0}
            <button type="button" class="sub" class:on={view === "packages" && groupFilter === ""} on:click={() => selectGroup("")}>
              {$t("Без группы")} <span class="count">{ungroupedCount}</span>
            </button>
          {/if}
        </nav>
        <nav class="nav">
          <button type="button" class:on={view === "downloads"} on:click={() => go("downloads")}>
            {@html icon("downloads")} {$t("Загрузки")}
            {#if downloading}<span class="badge">{Math.round(downloading.progress * 100)}%</span>{/if}
          </button>
          {#each activeModules as module (module.id)}
            {@const badge = $moduleStatus[module.id].badge}
            <button type="button" class:on={view === module.id} on:click={() => go(module.id)}>
              {@html icon(module.id)} {$t(module.title)}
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
            {@html icon("node")} {$t("Узел")}
          </button>
          <button type="button" class:on={view === "modules"} on:click={() => go("modules")}>
            {@html icon("modules")} {$t("Модули")}
          </button>
        </nav>
      </aside>

      <main class="main">
        {#if error}
          <div class="alert banner" role="alert">
            <span>{error}</span>
            <button type="button" class="close" aria-label={$t("Скрыть ошибку")} on:click={() => (error = "")}>{@html icon("close")}</button>
          </div>
        {/if}

        {#if tabs.length > 0}
          <div class="open-tabs" aria-label={$t("Открытые вкладки")}>
            <span class="label">{$t("Открыто")}</span>
            {#each tabs as tab (tab.id)}
              <button type="button" class="chip" class:asleep={tab.asleep} title={kindOf(tab)} on:click={() => void focusTab(tab.id)}>{tab.title}</button>
            {/each}
            {#if connected}<button type="button" class="chip" title={$t("Новая вкладка узла")} on:click={newNodeTab}>+</button>{/if}
            {#if mobile}<button type="button" class="chip all" on:click={() => void showTabs()}>{$t("Все · {count}", { count: tabs.length })}</button>{/if}
          </div>
        {/if}

        {#if view === "packages"}
          <div class="head">
            <h1>{groupFilter === "*" ? $t("Пакеты") : groupFilter === "" ? $t("Без группы") : groupFilter}</h1>
            {#if groupFilter !== "*" && groupFilter !== ""}
              <button type="button" class="btn sm ghost" on:click={() => renameGroup(groupFilter)}>{$t("Переименовать")}</button>
            {/if}
            <span class="spacer"></span>
            {#each activeModules as module (module.id)}
              {#if module.launch}
                {@const launch = module.launch}
                <button type="button" class="btn" on:click={() => runModule(module, launch.run)}>{@html icon(module.id)} {$t(launch.label)}</button>
              {/if}
            {/each}
            <button type="button" class="btn pri" disabled={transferBusy !== ""} on:click={importPackage}>
              {@html icon("plus")} {transferBusy === "import" ? $t("Импорт…") : $t("Импорт .nsp")}
            </button>
          </div>
          <div class="tools" class:hidden={packages.length === 0}>
            <div class="search">
              {@html icon("search")}
              <input bind:this={searchInput} bind:value={query} type="search" placeholder={$t("Поиск: название, модуль, узел, ID")} aria-label={$t("Поиск пакетов")} />
            </div>
            <select bind:value={groupFilter} aria-label={$t("Группа")} on:change={() => (selectedId = "")}>
              <option value="*">{$t("Все группы")}</option>
              {#each groupNames as group}<option value={group}>{group}</option>{/each}
              <option value="">{$t("Без группы")}</option>
            </select>
            <select bind:value={sortKey} aria-label={$t("Сортировка")}>
              <option value="added">{$t("Сначала новые")}</option>
              <option value="name">{$t("По названию")}</option>
              <option value="size">{$t("По размеру")}</option>
            </select>
          </div>

          {#if checked.size > 0}
            <div class="bulk">
              <b>{$t("Выбрано: {n}", { n: checked.size })}</b>
              <button type="button" class="btn sm" on:click={moveChecked}>{$t("Сменить группу")}</button>
              <button type="button" class="btn sm" disabled={transferBusy !== ""} on:click={exportChecked}>
                {transferBusy === "bulk" ? $t("Экспорт…") : $t("Экспорт")}
              </button>
              <button type="button" class="btn sm bad" on:click={deleteChecked}>{$t("Удалить")}</button>
              <button type="button" class="btn sm ghost" on:click={() => (checked = new Set())}>{$t("Снять выбор")}</button>
            </div>
          {/if}

          {#if downloading}
            <div class="strip">
              <span>{@html icon("downloads")} {$tm(downloading.message) || $t("Загрузка пакета")}</span>
              <span class="mono small">{Math.round(downloading.progress * 100)}%</span>
              <div class="bar"><i style:width="{downloading.progress * 100}%"></i></div>
            </div>
          {/if}

          {#if packages.length === 0}
            <div class="empty-state">
              <h2>{$t("Пакетов пока нет")}</h2>
              <p>{$t("Подключитесь к узлу и нажмите «Сохранить на устройство» в модуле, импортируйте файл .nsp или примите пакет по сети.")}</p>
              <div class="row-actions">
                <button type="button" class="btn pri" on:click={importPackage}>{$t("Импорт .nsp")}</button>
                {#if !connected}<button type="button" class="btn" on:click={() => go("node")}>{$t("Подключиться к узлу")}</button>{/if}
              </div>
            </div>
          {:else}
            <div class="list" aria-label={$t("Пакеты")}>
              <div class="pkg-row head-row">
                <input type="checkbox" checked={allShownChecked} on:change={toggleAllShown} aria-label={$t("Выбрать все")} />
                <button type="button" class:on={sortKey === "name"} on:click={() => (sortKey = "name")}>{$t("Название")}</button>
                <span class="c-group">{$t("Группа")}</span>
                <span class="c-seal">{$t("Защита")}</span>
                <button type="button" class="num" class:on={sortKey === "size"} on:click={() => (sortKey = "size")}>{$t("Размер")}</button>
                <button type="button" class="c-date" class:on={sortKey === "added"} on:click={() => (sortKey = "added")}>{$t("Сохранён")}</button>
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
                    aria-label={$t("Выбрать «{title}»", { title: packageTitle(item) })}
                  />
                  <button type="button" class="name" title={$t("Двойной щелчок или Enter: открыть")} on:click={() => (selectedId = item.container_id)}>
                    <b>{packageTitle(item)}</b>
                    <small>
                      {item.is_sealed ? (item.is_unlocked ? `${$t("пароль, открыт")} · ` : `${$t("с паролем")} · `) : ""}{packageSubtitle(item)}{item.display_alias && item.package_title ? ` · ${item.package_title}` : ""}
                    </small>
                  </button>
                  <span class="c-group">{#if packageGroup(item)}<span class="tag">{packageGroup(item)}</span>{:else}<span class="muted small">—</span>{/if}</span>
                  <span class="c-seal">
                    {#if item.is_sealed}
                      <span class="tag" class:warn={item.is_unlocked}>{@html icon("lock")} {item.is_unlocked ? $t("открыт") : $t("пароль")}</span>
                    {:else}
                      <span class="muted small">{$t("открытый")}</span>
                    {/if}
                  </span>
                  <span class="num">{formatSize(item.file_size)}</span>
                  <span class="c-date">{formatSavedAt(item.added_at)}</span>
                </div>
              {:else}
                <div class="empty">
                  {$t("Ничего не нашлось.")}
                  <button type="button" class="btn sm" on:click={() => { query = ""; groupFilter = "*"; }}>{$t("Сбросить фильтр")}</button>
                </div>
              {/each}
            </div>
          {/if}
        {:else if view === "downloads"}
          <div class="head">
            <h1>{$t("Загрузки")}</h1>
            <span class="spacer"></span>
            {#if downloadLog.length}<button type="button" class="btn sm ghost" on:click={() => (downloadLog = [])}>{$t("Очистить журнал")}</button>{/if}
          </div>
          <div class="section cards">
            <article class="card">
              {#if downloading}
                <div class="card-head">
                  <div class="card-title"><b>{$tm(downloading.message) || $t("Загрузка пакета")}</b><small>{$t("с узла {host}", { host: host(connection.node_url) })}</small></div>
                  <span class="tag acc">{Math.round(downloading.progress * 100)}%</span>
                </div>
                <div class="card-body"><div class="bar"><i style:width="{downloading.progress * 100}%"></i></div></div>
              {:else}
                <div class="card-head">
                  <div class="card-title">
                    <b>{$t("Сейчас ничего не загружается")}</b>
                    <small>{$t("Загрузка начинается на узле: «Сохранить на устройство» в модуле")}</small>
                  </div>
                  {#if connected}<button type="button" class="btn sm" on:click={showNode}>{@html icon("open")} {$t("Открыть узел")}</button>{/if}
                </div>
              {/if}
            </article>
            {#if downloadLog.length}
              <article class="card">
                {#each downloadLog as entry}
                  <div class="card-row">
                    <div class="card-title"><b>{$tm(entry.message)}</b><small>{formatTime(entry.at)}</small></div>
                    <span class="tag" class:acc={entry.status === "ready"} class:bad={entry.status === "failed"}>
                      {entry.status === "ready" ? $t("готово") : entry.status === "failed" ? $t("ошибка") : entry.status === "cancelled" ? $t("отменено") : entry.status}
                    </span>
                  </div>
                {/each}
              </article>
            {:else}
              <p class="note">{$t("Журнал этого запуска пуст.")}</p>
            {/if}
          </div>
        {:else if view === "node"}
          <div class="head">
            <h1>{$t("Узел")}</h1>
            <span class="spacer"></span>
            {#if mobile}<button type="button" class="btn" on:click={() => go("modules")}>{@html icon("modules")} {$t("Модули")}</button>{/if}
            {#if connected}<button type="button" class="btn pri" on:click={showNode}>{@html icon("open")} {$t("Открыть узел")}</button>{/if}
          </div>
          {#if connected}
            <div class="section cards">
              <article class="card">
                <div class="card-head">
                  <div class="card-title"><b>{host(connection.node_url)}</b><small class="mono">{connection.node_url}</small></div>
                  <span class="tag acc">{$t(labels[connection.status])}</span>
                </div>
                <div class="card-body">
                  {#if connection.message}<div class="small">{$tm(connection.message)}</div>{/if}
                  {#if mobile}
                    <div class="small muted">{$t("Узел открывается в отдельном WebView без доступа к командам приложения.")}</div>
                  {/if}
                  <dl class="kv">
                    <dt>{$t("Токен")}</dt><dd>{$t("в локальном зашифрованном хранилище")}</dd>
                    <dt>{$t("Тема")}</dt><dd>{themeId || $t("по умолчанию")} · {$t("меняется в шапке узла и в браузере")}</dd>
                  </dl>
                  <div class="row-actions">
                    {#if !mobile}<button type="button" class="btn sm" on:click={lock}>{@html icon("lock")} {$t("Заблокировать")}</button>{/if}
                    <button type="button" class="btn sm" on:click={disconnect}>{$t("Отключить узел")}</button>
                    <button type="button" class="btn sm ghost bad" on:click={resetVault}>{$t("Сбросить хранилище")}</button>
                  </div>
                </div>
              </article>
              <article class="card">
                <div class="card-head">
                  <div class="card-title"><b>{$t("Диагностика")}</b><small>{$t("Проверка соединения с узлом, токен не передаётся")}</small></div>
                  <button type="button" class="btn sm" on:click={runDiagnostics}>{$t("Запустить")}</button>
                </div>
                {#if diagnosticsOpen}<div class="card-body"><pre class="log" aria-live="polite">{diagnostics.map((line) => $tm(line)).join("\n")}</pre></div>{/if}
              </article>
            </div>
          {:else}
            <div class="connect">
              {#if vaultExists && connection.status !== "credentials_invalid"}
                <form class="form-card" on:submit|preventDefault={unlock} autocomplete="off">
                  <h2>{$t("Разблокировать хранилище")}</h2>
                  <div class="small muted">{$t("Сохранённый узел:")} <span class="mono">{connection.node_url}</span></div>
                  <label class="field">
                    {$t("Пароль локального хранилища")}
                    <input bind:value={vaultPassword} type="password" required disabled={submitting} autocomplete="off" />
                  </label>
                  {#if connection.message}<div class="note-line" data-status={connection.status}>{$tm(connection.message)}</div>{/if}
                  <button class="btn pri" type="submit" disabled={submitting}>{submitting ? $t("Разблокировка…") : $t("Разблокировать")}</button>
                  <div class="two">
                    <button type="button" class="btn ghost" on:click={() => go("packages")}>{$t("Только офлайн")}</button>
                    <button type="button" class="btn ghost bad" on:click={resetVault} disabled={submitting}>{$t("Забыл пароль")}</button>
                  </div>
                </form>
              {:else}
                <form class="form-card" on:submit|preventDefault={connect} autocomplete="off">
                  <h2>{$t("Подключение к узлу")}</h2>
                  <label class="field">
                    {$t("Адрес узла")}
                    <input bind:value={nodeUrl} type="url" inputmode="url" placeholder="https://sanctum.example.net" required disabled={submitting} spellcheck="false" />
                  </label>
                  <label class="field">
                    {$t("Мастер-токен")}
                    <input bind:value={masterToken} type="password" placeholder={$t("Вставьте токен доступа")} required disabled={submitting} autocomplete="off" />
                  </label>
                  <div class="two">
                    <label class="field">
                      {$t("Пароль хранилища")}
                      <input
                        bind:value={vaultPassword}
                        type="password"
                        minlength="10"
                        placeholder={$t("Минимум 10 символов")}
                        required={!rememberWithoutPassword}
                        disabled={submitting || rememberWithoutPassword}
                        autocomplete="new-password"
                      />
                    </label>
                    <label class="field">
                      {$t("Повторите")}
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
                      <span>{$t("Входить без пароля хранилища")}<small>{$t("Ключ хранится в защищённом Android Keystore этого устройства.")}</small></span>
                    </label>
                  {/if}
                  <label class="check">
                    <input bind:checked={allowInsecureHttp} type="checkbox" disabled={submitting} />
                    <span>{$t("Разрешить HTTP")}<small>{$t("Только в доверенной локальной сети: токен идёт без защиты TLS.")}</small></span>
                  </label>
                  {#if connection.message}<div class="note-line" data-status={connection.status}>{$tm(connection.message)}</div>{/if}
                  <button class="btn pri" type="submit" disabled={submitting}>{submitting ? (connectionProgress && $tm(connectionProgress)) || $t("Проверка…") : $t("Подключиться")}</button>
                  <button class="btn ghost" type="button" on:click={runDiagnostics} disabled={submitting || !nodeUrl}>{$t("Диагностика соединения")}</button>
                  {#if diagnosticsOpen}<pre class="log" aria-live="polite">{diagnostics.map((line) => $tm(line)).join("\n")}</pre>{/if}
                </form>
              {/if}
              <div class="cards">
                <article class="card">
                  <div class="card-head">
                    <div class="card-title"><b>{$t("Без подключения доступно")}</b><small>{$t("офлайн-пакеты, импорт и модули")}</small></div>
                  </div>
                  {#each [...packages].sort((a, b) => b.added_at - a.added_at).slice(0, 4) as item (item.container_id)}
                    <div class="card-row">
                      <div class="card-title"><b>{packageTitle(item)}</b><small>{packageModule(item)} · {formatSize(item.file_size)}</small></div>
                      <button type="button" class="btn sm" on:click={() => openPackage(item)}>{$t("Открыть")}</button>
                    </div>
                  {/each}
                  <div class="card-row actions">
                    <button type="button" class="btn sm" on:click={() => go("packages")}>{$t("Все пакеты ({n})", { n: packages.length })}</button>
                    {#each activeModules as module (module.id)}
                      {#if module.launch}
                        {@const launch = module.launch}
                        <button type="button" class="btn sm" on:click={() => runModule(module, launch.run)}>{$t(launch.label)}</button>
                      {/if}
                    {/each}
                  </div>
                </article>
                <article class="card">
                  <div class="card-body small muted">
                    {$t("Мастер-токен знает только ядро приложения: он лежит в локальном хранилище, зашифрованном Argon2id и XChaCha20-Poly1305. Пароль и ключ на диск не пишутся.")}
                  </div>
                </article>
              </div>
            </div>
          {/if}
        {/if}

        {#if view === "modules"}
          <div class="head">
            <h1>{$t("Модули")}</h1>
            <span class="spacer"></span>
            <button type="button" class="btn pri" disabled={moduleBusy !== ""} on:click={chooseModule}>{@html icon("plus")} {$t("Установить из файла")}</button>
          </div>
          <div class="section cards">
            {#each clientModules as module (module.id)}
              {@const on = enabledIds.has(module.id)}
              <article class="card">
                <div class="card-head">
                  <button type="button" class="card-open" aria-expanded={openedModule === module.id} on:click={() => toggleDetails(module.id)}>
                    {@html icon(module.id)}
                    <span class="card-title"><b>{$t(module.title)}</b><small>{$t(module.description)}</small></span>
                    {@html icon("chevron")}
                  </button>
                  <label class="check" title={on ? $t("Выключить модуль") : $t("Включить модуль")}>
                    <input
                      class="switch"
                      type="checkbox"
                      role="switch"
                      aria-label={$t("Модуль «{title}» включён", { title: $t(module.title) })}
                      checked={on}
                      disabled={moduleBusy !== ""}
                      on:change={(event) => toggleModule(module.id, event.currentTarget)}
                    />
                  </label>
                </div>
                {#if openedModule === module.id}
                  <div class="card-body">
                    <div class="small muted">{$t("Это часть самого клиента, отдельных разрешений у неё нет: её можно только выключить целиком.")}</div>
                  </div>
                {/if}
              </article>
            {/each}
            {#each installedModules as module (module.id)}
              {@const on = enabledIds.has(module.id)}
              {@const info = module.installed}
              <article class="card">
                <div class="card-head">
                  <button type="button" class="card-open" aria-expanded={openedModule === module.id} on:click={() => toggleDetails(module.id)}>
                    {@html icon("modules")}
                    <span class="card-title">
                      <b>{info.title}</b>
                      <small>{info.broken ? $t("Файл модуля повреждён: установите его заново") : info.description}</small>
                      {#if info.permissions.length}
                        <small>{$t("Разрешено {n} из {all}", { n: info.permissions.filter((asked) => asked.granted).length, all: info.permissions.length })}</small>
                      {/if}
                    </span>
                    {@html icon("chevron")}
                  </button>
                  {#if !info.broken}
                    {#if on}
                      <!-- A phone has no side menu to open it from. -->
                      <button type="button" class="btn sm narrow-only" disabled={moduleBusy !== ""} on:click={() => openInstalled(module)}>{$t("Открыть")}</button>
                    {/if}
                    <label class="check" title={on ? $t("Выключить модуль") : $t("Включить модуль")}>
                      <input
                        class="switch"
                        type="checkbox"
                        role="switch"
                        aria-label={$t("Модуль «{title}» включён", { title: info.title })}
                        checked={on}
                        disabled={moduleBusy !== ""}
                        on:change={(event) => toggleModule(module.id, event.currentTarget)}
                      />
                    </label>
                  {/if}
                </div>
                {#if !info.broken && openedModule === module.id}
                  <div class="card-body">
                    {#each askedByGroup(info.permissions, permissions) as group (group.id)}
                      <section class="permissions">
                        <h3>{$t(group.title)}</h3>
                        {#each group.items as { about, asked } (about.id)}
                          <label class="check">
                            <input
                              class="switch"
                              type="checkbox"
                              role="switch"
                              checked={asked.granted}
                              disabled={moduleBusy !== "" || !about.supported}
                              on:change={(event) => switchPermission(module.id, about.id, event.currentTarget)}
                            />
                            <span>
                              {$t(about.title)}
                              {#if about.danger}<span class="tag warn">{$t("опасное")}</span>{/if}
                              {#if !about.supported}<span class="tag">{$t("пока не поддерживается")}</span>{/if}
                              <small>{$t(about.detail)}{about.group === "node" ? ` ${$t("Разделы: {list}", { list: info.node.join(", ") })}` : ""}{about.id === "internet" ? ` ${$t("Адреса: {list}", { list: info.internet.join(", ") })}` : ""}</small>
                              <small>{$t("Зачем модулю: {reason}", { reason: asked.reason })}</small>
                              {#if asked.last_used}<small>{$t("Последний раз: {when}", { when: formatSavedAt(asked.last_used) })}</small>{:else if asked.granted}<small>{$t("Ещё не пользовался")}</small>{/if}
                              {#if about.id === "sync" && asked.granted && info.sync_error}<small role="status"><span class="tag warn">{$t("не получилось")}</span> {$tm(info.sync_error)}</small>{/if}
                            </span>
                          </label>
                        {/each}
                      </section>
                    {:else}
                      <div class="small muted">{$t("Модуль не просит никаких разрешений.")}</div>
                    {/each}
                  </div>
                {/if}
                {#if info.broken || openedModule === module.id}
                  <div class="card-row actions">
                    <div class="card-title"><small>{info.version ? $t("версия {version}", { version: info.version }) : $t("версия неизвестна")}</small></div>
                    <button type="button" class="btn sm ghost" disabled={moduleBusy !== ""} on:click={() => removeModule(module, false)}>{$t("Удалить")}</button>
                    <button type="button" class="btn sm ghost bad" disabled={moduleBusy !== ""} on:click={() => removeModule(module, true)}>{$t("Удалить с данными")}</button>
                  </div>
                {/if}
              </article>
            {/each}
            <details class="card standard">
              <summary>{$t("Какие бывают разрешения")}</summary>
              <div class="card-body">
                <div class="small muted">{$t("Модуль получает только то, что заявил и что вы включили. Мастер-токен, пароли пакетов, данные других модулей и запуск программ не получает никто.")}</div>
                {#each Object.entries(permissionGroups) as [id, title] (id)}
                  <section class="permissions">
                    <h3>{$t(title)}</h3>
                    {#each permissions.filter((about) => about.group === id) as about (about.id)}
                      <div class="small">
                        {$t(about.title)}
                        {#if about.danger}<span class="tag warn">{$t("опасное")}</span>{/if}
                        {#if !about.supported}<span class="tag">{$t("пока не поддерживается")}</span>{/if}
                        <small class="muted">{$t(about.detail)}</small>
                      </div>
                    {/each}
                  </section>
                {/each}
              </div>
            </details>
            <div class="small muted">{$t("Нажмите на модуль, чтобы увидеть его разрешения. Переключатель справа выключает модуль целиком: он пропадает из меню, данные остаются. Выключенное разрешение перестаёт действовать сразу, а после обновления модуля все разрешения снова выключены.")}</div>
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
        <aside class="inspector" aria-label={$t("Свойства пакета")}>
          <div class="insp-head">
            <h2>{packageTitle(item)}</h2>
            <button type="button" class="close" aria-label={$t("Закрыть свойства")} on:click={() => (selectedId = "")}>{@html icon("close")}</button>
          </div>
          <div class="insp-block">
            <button type="button" class="btn pri" on:click={() => openPackage(item)}>
              {@html icon(item.is_sealed ? "lock" : "open")} {item.is_sealed ? $t("Открыть с паролем") : $t("Открыть")}
            </button>
            {#if item.is_sealed && item.is_unlocked}
              <button type="button" class="btn" on:click={() => forgetPackageKey(item)}>{@html icon("lock")} {$t("Забыть ключ пакета")}</button>
            {/if}
          </div>
          <form class="insp-block" on:submit|preventDefault={() => saveEditing(item)}>
            <h3>{$t("Название и группа")}</h3>
            <label class="field">
              {$t("Название")}
              <input bind:value={editName} maxlength="64" placeholder={item.package_title?.trim() || item.container_id.slice(0, 8)} />
            </label>
            <label class="field">
              {$t("Группа")}
              <input bind:value={editGroup} maxlength="64" list="package-groups" placeholder={$t("Без группы")} />
            </label>
            <button type="submit" class="btn sm" disabled={editBusy}>{editBusy ? $t("Сохранение…") : $t("Сохранить")}</button>
          </form>
          <div class="insp-block">
            <h3>{$t("Файл")}</h3>
            <button type="button" class="btn sm left" disabled={transferBusy !== ""} on:click={() => exportPackage(item, false)}>
              {@html icon("downloads")} {transferBusy === `copy:${item.container_id}` ? $t("Экспорт…") : mobile ? $t("Экспорт в Загрузки") : $t("Экспорт .nsp")}
            </button>
            {#if !item.is_sealed}
              <button type="button" class="btn sm left" disabled={transferBusy !== ""} on:click={() => exportPackage(item, true)}>
                {@html icon("lock")} {transferBusy === `seal:${item.container_id}` ? $t("Экспорт…") : $t("Экспорт с паролем")}
              </button>
            {/if}
            {#each activeModules as module (module.id)}
              {#if module.packageAction}
                {@const action = module.packageAction}
                <button type="button" class="btn sm left" on:click={() => runModule(module, () => showToast(action.run(packageTitle(item))))}>
                  {@html icon(module.id)} {$t(action.label)}
                </button>
              {/if}
            {/each}
            {#if canShortcut(item)}
              <button type="button" class="btn sm left" on:click={() => addModuleShortcut(item)}>{$t("Ярлык на рабочий стол")}</button>
            {/if}
            <button type="button" class="btn sm left bad" on:click={() => removePackage(item)}>{$t("Удалить с устройства")}</button>
          </div>
          <div class="insp-block">
            <h3>{$t("Сведения")}</h3>
            <dl class="kv">
              <dt>{$t("Модуль")}</dt><dd>{packageModule(item)}</dd>
              {#if item.node_origin}<dt>{$t("Узел")}</dt><dd>{host(item.node_origin)}</dd>{/if}
              {#if item.package_title}<dt>{$t("Исходное имя")}</dt><dd>{item.package_title}</dd>{/if}
              <dt>{$t("Защита")}</dt><dd>{item.is_sealed ? (item.is_unlocked ? $t("пароль, ключ сейчас в памяти") : $t("пароль")) : $t("без пароля")}</dd>
              <dt>{$t("Размер")}</dt><dd>{formatSize(item.file_size)}</dd>
              <dt>{$t("Сохранён")}</dt><dd>{formatSavedAt(item.added_at)}</dd>
              {#if item.package_id}<dt>{$t("Пакет")}</dt><dd>{item.package_id}{item.package_revision != null ? ` · rev ${item.package_revision}` : ""}</dd>{/if}
              {#if item.root_url}<dt>{$t("Корень")}</dt><dd>{item.root_url}</dd>{/if}
              <dt>{$t("Контейнер")}</dt>
              <dd>{item.container_id} <button type="button" class="link" on:click={() => copyId(item.container_id)}>{$t("копировать")}</button></dd>
              <dt>{$t("Файл")}</dt><dd>{item.file_path}</dd>
            </dl>
          </div>
        </aside>
      {/if}
    </div>
  {/if}

  <footer class="status">
    <span><i class="dot" class:on={connected} class:warn={connection.status === "vault_locked"}></i>{$t(labels[connection.status])}{connection.node_url ? ` · ${host(connection.node_url)}` : ""}</span>
    <span>{$t("пакетов {n}", { n: packages.length })} · {formatSize(totalSize)}</span>
    {#each activeModules as module (module.id)}
      {@const line = $moduleStatus[module.id].line}
      {#if line}<span>{line}</span>{/if}
    {/each}
    <span class="right">{$t("тема узла {name}", { name: themeId || $t("по умолчанию") })}</span>
  </footer>

  <nav class="tabs" aria-label={$t("Разделы")} style:--tabs={tabOrder.length}>
    {#each tabOrder as key}
      <button type="button" class:on={view === key} on:click={() => go(key)}>
        {@html icon(key)}
        {$t(clientModules.find((module) => module.id === key)?.shortTitle ?? views[key] ?? "")}
        {#if key === "downloads" && downloading}<span class="badge">{Math.round(downloading.progress * 100)}</span>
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
    <div class="dialog palette" role="dialog" aria-modal="true" aria-label={$t("Команды")}>
      <input bind:this={paletteInput} bind:value={paletteQuery} on:input={() => (paletteIndex = 0)} placeholder={$t("Пакет, раздел, группа или команда")} aria-label={$t("Поиск команд")} />
      <ul>
        {#each paletteMatches as command, index}
          <li>
            <button type="button" class:on={index === paletteIndex} on:click={() => runPalette(index)} on:mousemove={() => (paletteIndex = index)}>
              <span class="ellipsis">{command.label}</span><small>{command.hint}</small>
            </button>
          </li>
        {:else}
          <li class="empty">{$t("Ничего не нашлось")}</li>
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
        <button type="button" class="btn ghost" disabled={dialogBusy} on:click={closeDialog}>{$t("Отмена")}</button>
        <button type="submit" class="btn" class:pri={!dialog.danger} class:bad={dialog.danger} disabled={dialogBusy}>{dialogBusy ? $t("Секунду…") : dialog.ok}</button>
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
          <p>{$t("Ярлык")} · {host(shortcutTarget.nodeOrigin)}</p>
        </div>
        <button type="button" class="close" aria-label={$t("Закрыть")} on:click={closeShortcut}>{@html icon("close")}</button>
      </header>
      {#if shortcutMode === "unlock"}
        <form class="dialog-body" on:submit|preventDefault={unlockShortcutTarget} autocomplete="off">
          <p class="small">{$t("Для онлайн-входа в исходный узел разблокируйте сохранённый мастер-токен.")}</p>
          <label class="field">
            {$t("Пароль локального хранилища")}
            <input bind:value={shortcutPassword} type="password" required disabled={shortcutBusy} autocomplete="off" />
          </label>
          {#if shortcutError}<div class="alert" role="alert">{shortcutError}</div>{/if}
          <button class="btn pri" type="submit" disabled={shortcutBusy}>{shortcutBusy ? $t("Проверка узла…") : $t("Открыть онлайн")}</button>
          <button class="btn ghost" type="button" on:click={() => (shortcutMode = "offline")}>{$t("Выбрать офлайн-версию")}</button>
        </form>
      {:else}
        <div class="dialog-body">
          <p class="small">{$t("Онлайн-сессии для исходного узла нет. Выберите сохранённую версию этого модуля.")}</p>
          {#if shortcutError}<div class="alert" role="alert">{shortcutError}</div>{/if}
          {#each shortcutPackages as candidate (candidate.container_id)}
            <button type="button" class="option" disabled={shortcutBusy} on:click={() => openShortcutOffline(candidate)}>
              <span><b>{packageTitle(candidate)}</b><small>{packageSubtitle(candidate)}</small></span>
              <span class="right"><b>{formatSize(candidate.file_size)}</b><small>{formatSavedAt(candidate.added_at)}</small></span>
            </button>
          {:else}
            <div class="note-line">{$t("На устройстве нет готовых офлайн-версий этого модуля.")}</div>
          {/each}
          {#if shortcutMatchesConnection(shortcutTarget) && connection.status === "vault_locked"}
            <button class="btn ghost" type="button" on:click={() => (shortcutMode = "unlock")}>{$t("Попробовать онлайн")}</button>
          {/if}
        </div>
      {/if}
    </div>
  </div>
{/if}

{#if passphraseOverlay}
  <PassphrasePrompt standalone={false} />
{/if}
