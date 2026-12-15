<script lang="ts">
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { open as pickFile, save as pickSavePath } from "@tauri-apps/plugin-dialog";
  import { onMount } from "svelte";
  import LanExchange from "./LanExchange.svelte";
  import PassphrasePrompt from "./PassphrasePrompt.svelte";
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
    importNsp,
    importNspFromDevice,
    disconnectNode,
    listNspPackages,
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
    type DriveMount,
    type DriveSyncPlan,
    type DriveMirrorDirection,
    type DriveMirrorPreview,
    type ImportNspResult,
    type ModuleShortcutTarget,
    type NspPackage,
  } from "./lib/api";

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
  let driveError = "";
  let pendingDriveBind: { workspaceId:number; workspaceTitle:string } | null = null;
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
  let libraryNotice = "";
  let transferBusy = "";
  let submitting = false;
  let connectionProgress = "";
  let error = "";
  let diagnostics: string[] = [];
  let diagnosticsOpen = false;
  let libraryManagerOpen = false;
  let lanOpen = false;
  let deletingPackage = "";
  // Which package the library manager is editing, and what is typed so far.
  let editingPackage = "";
  let editName = "";
  let editGroup = "";
  let editBusy = false;
  let renamingGroup = "";
  let renamingGroupTo = "";
  let downloadStatus: { status: string; progress: number; message: string } | null = null;
  let shortcutTarget: ModuleShortcutTarget | null = null;
  let shortcutMode: "unlock" | "offline" = "offline";
  let shortcutPassword = "";
  let shortcutError = "";
  let shortcutBusy = false;
  const appWindow = getCurrentWindow();

  const labels: Record<ConnectionState["status"], string> = {
    connected: "УЗЕЛ ДОСТУПЕН",
    disconnected: "НЕ ПОДКЛЮЧЕНО",
    vault_locked: "ХРАНИЛИЩЕ ЗАБЛОКИРОВАНО",
    unreachable: "УЗЕЛ НЕДОСТУПЕН",
    credentials_invalid: "ДОСТУП ОТОЗВАН",
  };

  async function initialize() {
    try {
      const [state, mobilePlatform] = await Promise.all([bootstrap(), isMobile()]);
      connection = state.connection;
      packages = await listNspPackages();
      driveMounts = await listDriveMounts();
      vaultExists = state.vault_exists;
      nodeUrl = connection.node_url ?? "";
      mobile = mobilePlatform;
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
      void listNspPackages().then((saved) => {
        packages = saved;
      });
    });
    const unlistenDownload = listen<{ status: string; progress: number; message: string }>(
      "download-status",
      (event) => {
        downloadStatus = event.payload;
      },
    );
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
    const unlistenDriveStatus = listen<{status:string;workspace_id:number;message?:string}>("drive-sync-status", (event) => {
      driveSyncMessage = event.payload.message ?? (event.payload.status === "complete" ? "Синхронизация завершена" : "Синхронизация выполняется…");
    });
    const unlistenDriveBind = listen<{ workspaceId:number; workspaceTitle:string }>("drive-bind-requested", async (event) => {
      driveError = "";
      driveMounts = await listDriveMounts();
      const currentOrigin = connection.node_url ? normalizedNode(connection.node_url) : "";
      const existing = driveMounts.find(
        (m) => (currentOrigin ? normalizedNode(m.node_origin) === currentOrigin : true) && m.workspace_id === event.payload.workspaceId,
      ) ?? driveMounts.find((m) => m.workspace_id === event.payload.workspaceId);
      if (existing) {
        await requestDriveSync(existing);
        return;
      }
      pendingDriveBind = event.payload;
      driveBindPath = "";
      driveBindError = "";
    });
    const handleDownloadRequest = (event: Event) => {
      const manifestUrl = (event as CustomEvent<unknown>).detail;
      if (typeof manifestUrl !== "string") return;
      void downloadPackage(manifestUrl)
        .then((queued) => {
          if (!queued) addDiagnostic("Package уже загружается");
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
      void unlisten.then((stop) => stop());
      void unlistenLibrary.then((stop) => stop());
      void unlistenDownload.then((stop) => stop());
      void unlistenPromptOpen.then((stop) => stop());
      void unlistenPromptClose.then((stop) => stop());
      void unlistenConnection.then((stop) => stop());
      void unlistenDriveBind.then((stop) => stop());
      void unlistenDriveStatus.then((stop) => stop());
      window.removeEventListener("netsanctum-download-request", handleDownloadRequest);
      window.removeEventListener("netsanctum-open-shortcut", handleShortcut);
      window.removeEventListener("netsanctum-incoming-nsp", handleIncomingNsp);
    };
  });

  async function connect() {
    error = "";
    addDiagnostic("UI: запущено подключение");
    if (!rememberWithoutPassword && vaultPassword !== vaultPasswordConfirmation) {
      error = "Пароли локального хранилища не совпадают.";
      return;
    }
    connectionProgress = "Проверяем доступ к узлу…";
    submitting = true;
    try {
      const request = {
        node_url: nodeUrl,
        master_token: masterToken,
        vault_password: vaultPassword,
        allow_insecure_http: allowInsecureHttp,
        remember_without_password: mobile && rememberWithoutPassword,
      };
      connection = await connectNode(request);
      vaultExists = true;
      masterToken = "";
      vaultPassword = "";
      vaultPasswordConfirmation = "";
    } catch (cause) {
      error = describeError(cause);
      addDiagnostic(`Ошибка подключения: ${error}`);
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
    diagnostics = ["Диагностика native HTTP запущена…"];
    try {
      diagnostics = await diagnoseNode(nodeUrl, allowInsecureHttp);
    } catch (cause) {
      diagnostics = [`Диагностика не выполнена: ${describeError(cause)}`];
    }
  }

  function addDiagnostic(message: string) {
    diagnostics = [...diagnostics.slice(-19), `${new Date().toLocaleTimeString()}: ${message}`];
  }

  async function unlock() {
    error = "";
    submitting = true;
    try {
      connection = await unlockVault(vaultPassword);
      if (connection.status === "credentials_invalid") vaultExists = false;
      vaultPassword = "";
    } catch (cause) {
      error = describeError(cause);
    } finally {
      vaultPassword = "";
      submitting = false;
    }
  }

  async function disconnect() {
    error = "";
    submitting = true;
    try {
      connection = await disconnectNode();
      nodeUrl = "";
      masterToken = "";
      vaultPassword = "";
      vaultPasswordConfirmation = "";
      vaultExists = false;
      allowInsecureHttp = false;
    } catch (cause) {
      error = describeError(cause);
    } finally {
      submitting = false;
    }
  }

  async function resetVault() {
    if (!confirm("Удалить сохранённый узел и локальный vault? Скачанные пакеты останутся на устройстве.")) {
      return;
    }
    error = "";
    submitting = true;
    try {
      connection = await resetConnection();
      vaultExists = false;
      nodeUrl = "";
      masterToken = "";
      vaultPassword = "";
      vaultPasswordConfirmation = "";
      allowInsecureHttp = false;
    } catch (cause) {
      error = describeError(cause);
    } finally {
      submitting = false;
    }
  }

  async function showNode() {
    error = "";
    submitting = true;
    try {
      await openNode();
    } catch (cause) {
      error = describeError(cause);
    } finally {
      submitting = false;
    }
  }

  function driveKey(mount:DriveMount):string { return `${mount.node_origin}\n${mount.workspace_id}`; }
  function changeDriveFolder(mount:DriveMount) {
    mirrorMount = null;
    pendingDriveBind = { workspaceId: mount.workspace_id, workspaceTitle: mount.workspace_title };
    driveBindPath = mount.local_path;
    driveBindError = "";
  }
  async function checkDrive(mount:DriveMount) {
    const key=driveKey(mount); driveBusy=key; error=""; driveError="";
    try { const plan=await planDriveSync(mount.node_origin,mount.workspace_id); drivePlans={...drivePlans,[key]:plan}; }
    catch(cause){driveError=describeError(cause); error=driveError;} finally{driveBusy="";}
  }
  async function requestDriveSync(mount:DriveMount) {
    const key=driveKey(mount); driveBusy=key; error=""; driveError=""; driveSyncMessage="Сравнение версий Drive…";
    try {
      const plan=await planDriveSync(mount.node_origin,mount.workspace_id);
      drivePlans={...drivePlans,[key]:plan};
      mirrorDirection=plan.local_changes>plan.remote_changes ? "pc_to_server" : "server_to_pc";
      driveSyncMessage="";
      mirrorMount=mount;
    } catch(cause){driveSyncMessage=""; driveError=describeError(cause); error=driveError;} finally{driveBusy="";}
  }
  function previewWork(p:DriveMirrorPreview):number {
    return p.files_to_copy+p.folders_to_create+p.files_to_replace+p.folders_to_replace+p.files_to_delete+p.folders_to_delete;
  }
  function previewDestructive(p:DriveMirrorPreview):number {
    return p.files_to_replace+p.folders_to_replace+p.files_to_delete+p.folders_to_delete;
  }
  async function syncDrive(mount:DriveMount,direction:DriveMirrorDirection) {
    const key=driveKey(mount); driveBusy=key; error=""; driveError="";
    try {
      const snapshot=drivePlans[key]?.snapshot_id;
      if(!snapshot) throw new Error("План синхронизации устарел. Сравните ещё раз.");
      const result=await mirrorDriveWorkspace(mount.node_origin,mount.workspace_id,direction,snapshot);
      mirrorMount=null;
      driveSyncMessage=`Точная копия создана. Файлов: ${result.copied_files} скопировано, ${result.replaced_files} заменено, ${result.deleted_files} удалено.`;
      drivePlans={...drivePlans,[key]:await planDriveSync(mount.node_origin,mount.workspace_id)};
      driveMounts=await listDriveMounts();
    } catch(cause){driveError=describeError(cause); error=driveError;} finally{driveBusy="";}
  }
  async function submitDriveBind(event:SubmitEvent) {
    event.preventDefault(); if(driveBindBusy || !pendingDriveBind) return;
    const path=driveBindPath.trim(); if(!path){driveBindError="Укажите путь к локальной папке.";return;}
    const target=pendingDriveBind;
    driveBindBusy=true;driveBindError="";driveError="";
    try {
      await bindDriveWorkspace(target.workspaceId,target.workspaceTitle,path);
      driveMounts=await listDriveMounts();
      pendingDriveBind=null;
      const currentOrigin=connection.node_url ? normalizedNode(connection.node_url) : "";
      const mounted=driveMounts.find(
        (m)=>(currentOrigin ? normalizedNode(m.node_origin)===currentOrigin : true) && m.workspace_id===target.workspaceId,
      ) ?? driveMounts.find((m)=>m.workspace_id===target.workspaceId);
      if(mounted){await requestDriveSync(mounted);}
    }
    catch(cause){driveBindError=describeError(cause);} finally {driveBindBusy=false;}
  }

  async function unbindDrive(mount:DriveMount) {
    if(!confirm(`Отвязать ${mount.workspace_title}? Файлы в локальной папке останутся.`)) return;
    try { await unlinkDriveWorkspace(mount.node_origin,mount.workspace_id); driveMounts=await listDriveMounts(); const key=driveKey(mount); const {[key]:_,...rest}=drivePlans; drivePlans=rest; }
    catch(cause){driveError=describeError(cause); error=driveError;}
  }
  function packageGroup(item: NspPackage): string {
    return item.group_name?.trim() ?? "";
  }

  // Groups are only names: one exists while some package carries it.
  $: groupNames = [...new Set(packages.map(packageGroup).filter(Boolean))].sort((a, b) => a.localeCompare(b));
  // Ungrouped packages first, then each group by name; the order inside is the library's own.
  $: sections = [
    { name: "", items: packages.filter((item) => !packageGroup(item)) },
    ...groupNames.map((name) => ({ name, items: packages.filter((item) => packageGroup(item) === name) })),
  ].filter((section) => section.items.length > 0);

  function startEditing(item: NspPackage) {
    editingPackage = item.container_id;
    editName = item.display_alias?.trim() ?? "";
    editGroup = packageGroup(item);
    error = "";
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
      packages = await listNspPackages();
      editingPackage = "";
    } catch (cause) {
      error = describeError(cause);
    } finally {
      editBusy = false;
    }
  }

  async function saveGroupRename(from: string) {
    const to = renamingGroupTo.trim();
    if (!to || to === from) {
      renamingGroup = "";
      return;
    }
    editBusy = true;
    error = "";
    try {
      await renameNspGroup(from, to);
      packages = await listNspPackages();
      renamingGroup = "";
    } catch (cause) {
      error = describeError(cause);
    } finally {
      editBusy = false;
    }
  }

  function packageTitle(item: NspPackage): string {
    const alias = item.display_alias?.trim();
    if (alias) return alias;
    const title = item.package_title?.trim();
    if (title) return title;
    return item.container_id.slice(0, 8);
  }

  function packageSubtitle(item: NspPackage): string {
    const module = item.module_title?.trim() || item.module_id?.trim() || "NSP";
    return item.node_origin ? `${module} · ${new URL(item.node_origin).host}` : module;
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
      packages = await listNspPackages();
      libraryNotice = importNotice(result);
      await openPackage(result.package);
    } catch (cause) {
      error = describeError(cause);
    }
  }

  async function importPackage() {
    error = "";
    libraryNotice = "";
    transferBusy = "import";
    try {
      if (mobile) {
        // content:// URIs from the dialog plugin are not paths Rust can open;
        // the native side picks and copies the file instead.
        const result = await importNspFromDevice();
        if (!result) return;
        packages = await listNspPackages();
        libraryNotice = importNotice(result);
        return;
      }
      const picked = await pickFile({
        multiple: false,
        directory: false,
        title: "Импортировать офлайн-пакет",
        filters: [{ name: "NetSanctum package", extensions: ["nsp"] }],
      });
      if (typeof picked !== "string") return;
      const result = await importNsp(picked);
      packages = await listNspPackages();
      libraryNotice = importNotice(result);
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
    libraryNotice = "";
    transferBusy = `${seal ? "seal" : "copy"}:${item.container_id}`;
    try {
      if (mobile) {
        const location = await exportNspToDevice(item.container_id, exportFileName(item), seal);
        if (location) libraryNotice = `Экспортировано: ${location}`;
        return;
      }
      const destination = await pickSavePath({
        title: seal ? "Экспортировать запечатанную копию" : "Экспортировать пакет",
        defaultPath: exportFileName(item),
        filters: [{ name: "NetSanctum package", extensions: ["nsp"] }],
      });
      if (!destination) return;
      const done = await exportNspPackage(item.container_id, destination, seal);
      if (done) libraryNotice = `Экспортировано: ${destination}`;
    } catch (cause) {
      error = describeError(cause);
    } finally {
      transferBusy = "";
    }
  }

  async function removePackage(item: NspPackage) {
    if (!confirm(`Удалить «${packageTitle(item)}» и его файлы с устройства?`)) return;
    deletingPackage = item.container_id;
    error = "";
    try {
      await deleteNspPackage(item.container_id);
      packages = await listNspPackages();
    } catch (cause) {
      error = describeError(cause);
    } finally {
      deletingPackage = "";
    }
  }

  async function addModuleShortcut(item: NspPackage) {
    if (!item.node_origin || !item.module_id || !item.module_title || !item.root_url) return;
    const host = new URL(item.node_origin).host;
    const name = prompt("Название ярлыка", `${item.module_title} · ${host}`)?.trim();
    if (!name) return;
    try {
      await createModuleShortcut(
        item.node_origin,
        item.module_id,
        item.module_title,
        item.root_url,
        name,
        defaultIconText(item.module_title),
      );
    } catch (cause) {
      error = describeError(cause);
    }
  }

  function defaultIconText(title: string): string {
    return title
      .trim()
      .split(/\s+/)
      .map((word) => word[0])
      .join("")
      .slice(0, 2)
      .toUpperCase() || "NC";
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
        shortcutError = "Сохранённая online-сессия больше не действует.";
      } catch (cause) {
        shortcutError = `Онлайн-версия недоступна: ${describeError(cause)}`;
      }
    }
    shortcutMode = shortcutMatchesConnection(target) && connection.status === "vault_locked"
      ? "unlock"
      : "offline";
  }

  async function openShortcutOnline(target: ModuleShortcutTarget) {
    if (target.modulePath) {
      await openNodeModule(target.modulePath);
    } else {
      await openNode();
    }
  }

  async function unlockShortcutTarget() {
    if (!shortcutTarget) return;
    shortcutBusy = true;
    shortcutError = "";
    try {
      connection = await unlockShortcut(shortcutPassword);
      shortcutPassword = "";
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
        const leftSource =
          normalizedNode(left.node_origin) === normalizedNode(target.nodeOrigin) ? 1 : 0;
        const rightSource =
          normalizedNode(right.node_origin) === normalizedNode(target.nodeOrigin) ? 1 : 0;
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

  function formatSavedAt(value: string): string {
    const timestamp = Number(value);
    if (!Number.isFinite(timestamp)) return value;
    return new Date(timestamp * 1000).toLocaleString();
  }

  function closeShortcut() {
    shortcutTarget = null;
    shortcutPassword = "";
    shortcutError = "";
    shortcutBusy = false;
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
</script>

<svelte:head>
  <title>Netsanctum Client</title>
</svelte:head>

{#if !mobile}
<div class="window-titlebar" data-tauri-drag-region role="toolbar" aria-label="Управление окном">
  <div class="titlebar-nav">
    <button type="button" title="Назад" aria-label="Назад" on:click={() => navigateBack()}>←</button>
    <button type="button" title="Client Home" aria-label="Client Home" on:click={() => showHome()}>NC</button>
    <span class="titlebar-product">NETSANCTUM CLIENT</span>
  </div>
  <div class="titlebar-modules" data-tauri-drag-region></div>
  <div class="window-controls">
    <button type="button" title="Свернуть" aria-label="Свернуть" on:click={() => appWindow.minimize()}>−</button>
    <button type="button" title="Развернуть" aria-label="Развернуть" on:click={() => appWindow.toggleMaximize()}>□</button>
    <button class="window-hide" type="button" title="Скрыть в tray" aria-label="Скрыть в tray" on:click={() => hideToTray()}>×</button>
  </div>
</div>
{/if}

<main class:mobile class="app-shell">
  <header class="topbar">
    <div class="brand-mark" aria-hidden="true">NC</div>
    <div>
      <p class="eyebrow">PRIVATE OUTPOST</p>
      <h1>Netsanctum <span>Client</span></h1>
    </div>
    <div class="topbar-status" data-status={connection.status}>
      <span class="status-light"></span>
      {labels[connection.status]}
    </div>
  </header>

  {#if loading}
    <section class="loading-state" aria-live="polite">
      <span></span><span></span><span></span>
      Проверяем локальное хранилище и соединение
    </section>
  {:else}
    <div class="workspace">
      <section class="connection-panel">
        <div class="section-number">01</div>
        <p class="eyebrow">REMOTE NODE</p>
        <h2>Подключение</h2>
        <p class="section-copy">
          Мастер-токен используется только Rust-ядром и хранится в локальном зашифрованном vault.
        </p>

        {#if vaultExists && connection.status !== "connected" && connection.status !== "credentials_invalid"}
        <form on:submit|preventDefault={unlock} autocomplete="off">
          <div class="locked-node">
            <span>СОХРАНЁННЫЙ УЗЕЛ</span>
            <strong>{connection.node_url}</strong>
          </div>

          <label for="vault-unlock-password">Пароль локального хранилища</label>
          <input
            id="vault-unlock-password"
            bind:value={vaultPassword}
            type="password"
            placeholder="Введите пароль vault"
            required
            disabled={submitting}
            autocomplete="off"
          />

          {#if error}
            <div class="error-message" role="alert">{error}</div>
          {/if}

          {#if connection.message}
            <div class="connection-message" data-status={connection.status}>{connection.message}</div>
          {/if}

          <button class="primary-button" type="submit" disabled={submitting}>
            {submitting ? "РАЗБЛОКИРОВКА…" : "РАЗБЛОКИРОВАТЬ"}
            <span aria-hidden="true">→</span>
          </button>
          <button class="secondary-button" type="button" on:click={resetVault} disabled={submitting}>
            ЗАБЫЛ ПАРОЛЬ VAULT
          </button>
        </form>
        {:else}
        <form on:submit|preventDefault={connect} autocomplete="off">
          <label for="node-url">Адрес узла</label>
          <input
            id="node-url"
            bind:value={nodeUrl}
            type="url"
            inputmode="url"
            placeholder="https://sanctum.example.net"
            required
            disabled={submitting || connection.status === "connected"}
            spellcheck="false"
          />

          <label for="master-token">Мастер-токен</label>
          <input
            id="master-token"
            bind:value={masterToken}
            type="password"
            placeholder="Вставьте токен доступа"
            required
            disabled={submitting || connection.status === "connected"}
            autocomplete="off"
          />

          <div class="vault-fields">
            <div>
              <label for="vault-password">Пароль локального хранилища</label>
              <input
                id="vault-password"
                bind:value={vaultPassword}
                type="password"
                minlength="10"
                placeholder="Минимум 10 символов"
                required={!rememberWithoutPassword}
                disabled={submitting || connection.status === "connected" || rememberWithoutPassword}
                autocomplete="new-password"
              />
            </div>
            <div>
              <label for="vault-password-confirmation">Повторите пароль</label>
              <input
                id="vault-password-confirmation"
                bind:value={vaultPasswordConfirmation}
                type="password"
                minlength="10"
                placeholder="Повторите пароль"
                required={!rememberWithoutPassword}
                disabled={submitting || connection.status === "connected" || rememberWithoutPassword}
                autocomplete="new-password"
              />
            </div>
          </div>

          {#if mobile}
            <label class="insecure-option">
              <input bind:checked={rememberWithoutPassword} type="checkbox" disabled={submitting} />
              <span>
                Входить без пароля vault
                <small>Ключ хранится в защищённом Android Keystore этого устройства.</small>
              </span>
            </label>
          {/if}

          <label class="insecure-option">
            <input
              bind:checked={allowInsecureHttp}
              type="checkbox"
              disabled={submitting || connection.status === "connected"}
            />
            <span>
              Разрешить HTTP
              <small>Только для доверенной локальной сети. Токен передаётся без защиты TLS.</small>
            </span>
          </label>

          {#if error}
            <div class="error-message" role="alert">{error}</div>
          {/if}

          {#if connection.message}
            <div class="connection-message" data-status={connection.status}>{connection.message}</div>
          {/if}

           {#if connection.status === "connected"}
            {#if mobile}
              <div class="connection-message" data-status={connection.status}>
                Защищённая сессия создана. Узел откроется в отдельном WebView без доступа к Tauri IPC.
              </div>
            {/if}
            <button class="primary-button" type="button" on:click={showNode} disabled={submitting}>
              ОТКРЫТЬ УЗЕЛ
              <span aria-hidden="true">→</span>
            </button>
            <button class="secondary-button" type="button" on:click={disconnect} disabled={submitting}>
              Отключить узел
            </button>
          {:else}
            <button class="primary-button" type="submit" disabled={submitting}>
              {submitting ? connectionProgress || "ПРОВЕРКА…" : "ПОДКЛЮЧИТЬСЯ"}
              <span aria-hidden="true">→</span>
            </button>
          {/if}
        </form>
        {/if}

        <div class="security-note">
          <span aria-hidden="true">◆</span>
          <div>
            <strong>Локальный парольный vault</strong>
            <p>Argon2id + XChaCha20-Poly1305. Пароль и ключ шифрования никогда не записываются на диск.</p>
          </div>
        </div>
        {#if mobile}
          <button class="diagnostics-button" type="button" on:click={runDiagnostics} disabled={submitting || !nodeUrl}>
            ДИАГНОСТИКА NATIVE HTTP
          </button>
          {#if diagnosticsOpen}
            <pre class="diagnostics-log" aria-live="polite">{diagnostics.join("\n")}</pre>
          {/if}
        {/if}
      </section>

      <section class="library-panel">
        <section class="drive-sync-panel">
          <div class="drive-section-heading"><div><p class="eyebrow">ON-DEMAND SYNC</p><h2>Синхронизируемые папки</h2></div><span class="drive-count">{driveMounts.length} подключено</span></div>
          {#if driveSyncMessage}<p class="drive-sync-message" role="status">{driveSyncMessage}</p>{/if}
          {#if driveError}<div class="error-message" role="alert">{driveError}</div>{/if}
          {#if driveMounts.length === 0}<p class="empty-library">Папок пока нет. Нажмите кнопку синхронизации в Drive, чтобы выбрать локальную папку и запустить синхронизацию.</p>{/if}
          {#each driveMounts as mount}
            {@const key = driveKey(mount)}
            <article class="drive-mount-card">
              <div><strong>{mount.workspace_title}</strong><p>{mount.local_path}</p><small>Последняя синхронизация: {mount.last_synced_at ?? "ещё не выполнялась"} · rev {mount.base_revision}</small></div>
              <div class="drive-actions">
                <button type="button" class="primary" disabled={driveBusy===key} on:click={() => requestDriveSync(mount)}>{driveBusy===key ? "Сравнение…" : "Синхронизировать"}</button>
                <button type="button" disabled={driveBusy===key} on:click={() => checkDrive(mount)}>Проверить изменения</button>
                <button type="button" class="quiet" disabled={driveBusy===key} on:click={() => changeDriveFolder(mount)}>Папка…</button>
                <button type="button" class="quiet" disabled={driveBusy===key} on:click={() => unbindDrive(mount)}>Отвязать</button>
              </div>
              {#if drivePlans[key]}
                <div class="drive-plan">
                  <p>{drivePlans[key].changes.length} изменений · {drivePlans[key].conflicts.length} конфликтов · сервер rev {drivePlans[key].head_revision}</p>
                  {#each drivePlans[key].changes as change}<div class="drive-change"><code>{change.action}</code><span>{change.relative_path}</span></div>{/each}
                  <p class="drive-change-note">На ПК: {drivePlans[key].local_changes} · На сервере: {drivePlans[key].remote_changes}</p>
                </div>
              {/if}
            </article>
          {/each}
        </section>
        <div class="library-heading">
          <div>
            <p class="eyebrow">LOCAL ARCHIVE</p>
            <h2>Офлайн-пакеты</h2>
          </div>
          <div class="library-heading-actions">
            <button type="button" on:click={importPackage} disabled={transferBusy !== ""}>
              {transferBusy === "import" ? "ИМПОРТ…" : "ИМПОРТ .NSP"}
            </button>
            <button type="button" on:click={() => (lanOpen = true)}>
              ОБМЕН ПО СЕТИ
            </button>
            <button type="button" on:click={() => (libraryManagerOpen = true)} disabled={packages.length === 0}>
              УПРАВЛЕНИЕ
            </button>
            <div class="module-count"><strong>{packages.length}</strong><span>ПАКЕТОВ</span></div>
          </div>
        </div>

        {#if downloadStatus}
          <div class="download-strip" data-status={downloadStatus.status}>
            <div>
              <strong>{downloadStatus.status === "ready" ? "СОХРАНЕНО" : downloadStatus.status === "failed" ? "ОШИБКА" : downloadStatus.status === "cancelled" ? "ОТМЕНЕНО" : "ЗАГРУЗКА"}</strong>
              <span>{downloadStatus.message}</span>
            </div>
            <small>{Math.round(downloadStatus.progress * 100)}%</small>
          </div>
        {/if}

        {#if error}
          <div class="error-message" role="alert">{error}</div>
        {/if}
        {#if libraryNotice}
          <div class="connection-message" data-status="connected" role="status">{libraryNotice}</div>
        {/if}

        {#if packages.length === 0}
          <div class="empty-library">
            <div class="empty-glyph" aria-hidden="true">
              <span></span><span></span><span></span>
            </div>
            <h3>Локальный архив пуст</h3>
            <p>Подключитесь к узлу и используйте «Сохранить на устройство» внутри доступного модуля.</p>
          </div>
        {:else}
          {#each sections as section}
            {#if groupNames.length > 0}
              <h3 class="group-heading">{section.name || "БЕЗ ГРУППЫ"} <small>{section.items.length}</small></h3>
            {/if}
            <div class="module-grid">
            {#each section.items as item}
              <article class="module-card">
                <div class="module-card-header">
                  <div class="module-icon">{packageTitle(item).slice(0, 2).toUpperCase()}</div>
                  <div>
                    <h3>{packageTitle(item)}</h3>
                    <p>{packageSubtitle(item)}</p>
                  </div>
                </div>
                <div class="package-list">
                  <div class="package-row">
                    <span>{item.is_sealed ? "SEALED" : item.package_id || item.container_id.slice(0, 12)}</span>
                    <small data-status={item.is_unlocked ? "ready" : "downloaded"}>
                      {formatSize(item.file_size)}
                    </small>
                  </div>
                </div>
                <footer>
                  <span>{item.is_sealed ? "Нужен пароль" : "Открывается без пароля"} · {formatSavedAt(String(item.added_at))}</span>
                  <button type="button" on:click={() => openPackage(item)}>ОТКРЫТЬ</button>
                </footer>
              </article>
            {/each}
          </div>
          {/each}
        {/if}
      </section>
    </div>
  {/if}
</main>

{#if shortcutTarget}
  {@const shortcutPackages = offlineShortcutPackages(shortcutTarget)}
  <div class="shortcut-overlay" role="dialog" aria-modal="true" aria-labelledby="shortcut-title">
    <section class="shortcut-panel">
      <header>
        <div>
          <p class="eyebrow">SMART SHORTCUT</p>
          <h2 id="shortcut-title">{shortcutTarget.moduleTitle || shortcutTarget.moduleId}</h2>
          <small>{new URL(shortcutTarget.nodeOrigin).host}</small>
        </div>
        <button type="button" on:click={closeShortcut}>ЗАКРЫТЬ</button>
      </header>

      {#if shortcutMode === "unlock"}
        <form on:submit|preventDefault={unlockShortcutTarget} autocomplete="off">
          <p>Для онлайн-входа в исходный узел разблокируйте сохранённый мастер-токен.</p>
          <label for="shortcut-vault-password">Пароль локального хранилища</label>
          <input
            id="shortcut-vault-password"
            bind:value={shortcutPassword}
            type="password"
            required
            disabled={shortcutBusy}
            autocomplete="off"
          />
          {#if shortcutError}
            <div class="error-message" role="alert">{shortcutError}</div>
          {/if}
          <button class="primary-button" type="submit" disabled={shortcutBusy}>
            {shortcutBusy ? "ПРОВЕРКА УЗЛА…" : "ОТКРЫТЬ ОНЛАЙН"}
          </button>
          <button class="secondary-button" type="button" on:click={() => (shortcutMode = "offline")}>
            ВЫБРАТЬ ОФЛАЙН-ВЕРСИЮ
          </button>
        </form>
      {:else}
        <p class="shortcut-explanation">
          Доступной online-сессии для исходного узла нет. Выберите сохранённую версию этого модуля.
        </p>
        {#if shortcutError}
          <div class="error-message" role="alert">{shortcutError}</div>
        {/if}
        {#if shortcutPackages.length === 0}
          <div class="shortcut-empty">
            На устройстве нет готовых офлайн-версий этого модуля.
          </div>
        {:else}
          <div class="shortcut-options">
            {#each shortcutPackages as candidate}
              <button
                type="button"
                disabled={shortcutBusy}
                on:click={() => openShortcutOffline(candidate)}
              >
                <span>
                  <strong>{packageTitle(candidate)}</strong>
                  <small>{packageSubtitle(candidate)}</small>
                </span>
                <span>
                  <strong>{formatSize(candidate.file_size)}</strong>
                  <small>{formatSavedAt(String(candidate.added_at))}</small>
                </span>
              </button>
            {/each}
          </div>
        {/if}
        {#if shortcutMatchesConnection(shortcutTarget) && connection.status === "vault_locked"}
          <button class="secondary-button" type="button" on:click={() => (shortcutMode = "unlock")}>
            ПОПРОБОВАТЬ ОНЛАЙН
          </button>
        {/if}
      {/if}
    </section>
  </div>
{/if}





{#if pendingDriveBind}
  <div class="drive-modal-backdrop" role="presentation" on:click={(event) => event.target===event.currentTarget && (pendingDriveBind=null)}>
    <dialog open class="drive-modal" aria-modal="true" aria-labelledby="drive-bind-title">
      <header><div><p class="eyebrow">ПРИВЯЗКА WORKSPACE</p><h2 id="drive-bind-title">{pendingDriveBind.workspaceTitle}</h2></div><button type="button" class="drive-modal-close" aria-label="Закрыть" on:click={() => (pendingDriveBind=null)}>×</button></header>
      <form on:submit={submitDriveBind}>
        <label for="drive-local-path">Локальная папка</label>
        <input id="drive-local-path" bind:value={driveBindPath} placeholder={mobile ? "Папка в хранилище приложения" : "/home/user/Projects"} required autocomplete="off" />
        <p class="drive-modal-help">Укажите путь к локальной папке (если её нет, она будет создана). После привязки сразу откроется окно синхронизации.</p>
        {#if driveBindError}<p class="error-message" role="alert">{driveBindError}</p>{/if}
        <footer><button type="button" class="quiet" on:click={() => (pendingDriveBind=null)}>Отмена</button><button type="submit" class="primary" disabled={driveBindBusy}>{driveBindBusy ? "Проверка…" : "Привязать и синхронизировать"}</button></footer>
      </form>
    </dialog>
  </div>
{/if}

{#if mirrorMount && drivePlans[driveKey(mirrorMount)]}
  {@const mirrorKey=driveKey(mirrorMount)}
  {@const mirrorPlan=drivePlans[mirrorKey]}
  {@const selectedPreview=mirrorDirection==="pc_to_server" ? mirrorPlan.mirror_pc_to_server : mirrorPlan.mirror_server_to_pc}
  <div class="drive-modal-backdrop" role="presentation">
    <dialog open class="drive-modal drive-conflict-modal" aria-modal="true" aria-labelledby="drive-mirror-title">
      <header><div><p class="eyebrow">ТОЧНАЯ КОПИЯ DRIVE · REV {mirrorPlan.head_revision}</p><h2 id="drive-mirror-title">{mirrorMount.workspace_title}</h2><p class="drive-modal-help">Папка: {mirrorMount.local_path}</p></div><button type="button" class="drive-modal-close" aria-label="Закрыть" on:click={() => (mirrorMount=null)}>×</button></header>
      <p class="drive-diff-summary">С момента последней синхронизации: на ПК — {mirrorPlan.local_changes}, на сервере — {mirrorPlan.remote_changes} изменений. Сравнение основано на содержимом и ревизиях, не на часах устройств.</p>
      {#if mirrorPlan.local_changes>mirrorPlan.remote_changes}<p class="drive-recommendation">На ПК больше изменений — предлагаем сделать сервер точной копией ПК.</p>
      {:else if mirrorPlan.remote_changes>mirrorPlan.local_changes}<p class="drive-recommendation">На сервере больше изменений — предлагаем сделать ПК точной копией сервера.</p>
      {:else if mirrorPlan.local_changes>0}<p class="drive-recommendation">Изменения есть с обеих сторон — выберите, какая копия будет источником.</p>
      {:else}<p class="drive-recommendation">Изменений не обнаружено.</p>{/if}
      <div class="drive-direction-options">
        <label class:chosen={mirrorDirection==="server_to_pc"}>
          <input type="radio" name="drive-mirror-direction" bind:group={mirrorDirection} value="server_to_pc" />
          <span><strong>Синхронизировать с сервера на ПК</strong><small>Локальная папка станет точной копией сервера.</small></span>
        </label>
        <label class:chosen={mirrorDirection==="pc_to_server"}>
          <input type="radio" name="drive-mirror-direction" bind:group={mirrorDirection} value="pc_to_server" />
          <span><strong>Синхронизировать с ПК на сервер</strong><small>Серверное хранилище станет точной копией локальной папки.</small></span>
        </label>
      </div>
      <div class="drive-mirror-preview">
        <h3>Что изменится в целевой копии</h3>
        <p>Скопировать: {selectedPreview.files_to_copy} файлов, создать {selectedPreview.folders_to_create} папок.</p>
        <p>Заменить: {selectedPreview.files_to_replace} файлов, {selectedPreview.folders_to_replace} папок.</p>
        <p>Удалить отсутствующие в источнике: {selectedPreview.files_to_delete} файлов, {selectedPreview.folders_to_delete} папок.</p>
        {#if previewDestructive(selectedPreview)>0}<p class="drive-destructive-warning">Внимание: заменённые и отсутствующие в источнике данные целевой копии будут удалены без сохранения конфликтной копии.</p>{/if}
        {#if previewWork(selectedPreview)===0}<p class="drive-no-diff">Выбранная сторона уже совпадает с целевой копией.</p>{/if}
      </div>
      {#if driveError}<div class="error-message" role="alert">{driveError}</div>{/if}
      <footer><button type="button" class="quiet" on:click={() => changeDriveFolder(mirrorMount!)}>Сменить папку</button><button type="button" class="quiet" on:click={() => (mirrorMount=null)}>Отмена</button><button type="button" class="primary" disabled={driveBusy===mirrorKey || !mirrorDirection || previewWork(selectedPreview)===0} on:click={() => syncDrive(mirrorMount!,mirrorDirection!)}>{driveBusy===mirrorKey ? "Копирование…" : "Подтвердить точную копию"}</button></footer>
    </dialog>
  </div>
{/if}

{#if lanOpen}
  <LanExchange
    {packages}
    title={packageTitle}
    size={formatSize}
    describe={describeError}
    onClose={() => (lanOpen = false)}
    onReceived={async () => (packages = await listNspPackages())}
  />
{/if}

{#if libraryManagerOpen}
  <div class="library-manager" role="dialog" aria-modal="true" aria-labelledby="library-manager-title">
    <header>
      <div>
        <p class="eyebrow">LOCAL STORAGE</p>
        <h2 id="library-manager-title">Управление библиотекой</h2>
      </div>
      <button type="button" on:click={() => (libraryManagerOpen = false)}>ЗАКРЫТЬ</button>
    </header>

    {#if error}
      <div class="error-message" role="alert">{error}</div>
    {/if}
    {#if libraryNotice}
      <div class="connection-message" data-status="connected" role="status">{libraryNotice}</div>
    {/if}

    {#if groupNames.length > 0}
      <div class="group-bar">
        {#each groupNames as name}
          {#if renamingGroup === name}
            <form on:submit|preventDefault={() => saveGroupRename(name)}>
              <input bind:value={renamingGroupTo} maxlength="64" aria-label="Новое имя группы" />
              <button type="submit" disabled={editBusy}>OK</button>
              <button type="button" on:click={() => (renamingGroup = "")}>ОТМЕНА</button>
            </form>
          {:else}
            <span>
              {name}
              <button type="button" title="Переименовать группу" on:click={() => { renamingGroup = name; renamingGroupTo = name; }}>ИЗМЕНИТЬ</button>
            </span>
          {/if}
        {/each}
      </div>
    {/if}
    <datalist id="package-groups">
      {#each groupNames as name}<option value={name}></option>{/each}
    </datalist>

    <div class="library-manager-list">
      {#each packages as item}
        <article>
          <div class="library-manager-module-heading">
            <div>
              <h3>{packageTitle(item)}</h3>
              <p>{packageSubtitle(item)}{packageGroup(item) ? ` · ${packageGroup(item)}` : ""}</p>
            </div>
            {#if mobile}
              <button type="button" on:click={() => addModuleShortcut(item)}>ЯРЛЫК</button>
            {/if}
            <button type="button" on:click={() => (editingPackage === item.container_id ? (editingPackage = "") : startEditing(item))}>
              {editingPackage === item.container_id ? "СКРЫТЬ" : "НАЗВАНИЕ И ГРУППА"}
            </button>
          </div>
          {#if editingPackage === item.container_id}
            <form class="package-edit" on:submit|preventDefault={() => saveEditing(item)}>
              <label>
                Название
                <input bind:value={editName} maxlength="64" placeholder={item.package_title?.trim() || item.container_id.slice(0, 8)} />
              </label>
              <label>
                Группа
                <input bind:value={editGroup} maxlength="64" list="package-groups" placeholder="Без группы" />
              </label>
              <button type="submit" disabled={editBusy}>{editBusy ? "СОХРАНЕНИЕ…" : "СОХРАНИТЬ"}</button>
            </form>
          {/if}
          <div class="library-manager-item">
            <div>
              <strong>{item.container_id.slice(0, 16)}</strong>
              <small>{formatSize(item.file_size)} · {item.is_sealed ? "sealed" : "open"} · {formatSavedAt(String(item.added_at))}</small>
            </div>
            <div class="library-manager-actions">
              <button
                type="button"
                title={mobile ? "Сохранить в Загрузки/NetSanctum" : undefined}
                disabled={transferBusy !== ""}
                on:click={() => exportPackage(item, false)}
              >
                {transferBusy === `copy:${item.container_id}` ? "ЭКСПОРТ…" : "ЭКСПОРТ"}
              </button>
              {#if !item.is_sealed}
                <button
                  type="button"
                  title="Копия, защищённая новой парольной фразой"
                  disabled={transferBusy !== ""}
                  on:click={() => exportPackage(item, true)}
                >
                  {transferBusy === `seal:${item.container_id}` ? "ЭКСПОРТ…" : "ЭКСПОРТ С ПАРОЛЕМ"}
                </button>
              {/if}
              <button type="button" disabled={deletingPackage === item.container_id} on:click={() => removePackage(item)}>
                {deletingPackage === item.container_id ? "УДАЛЕНИЕ…" : "УДАЛИТЬ"}
              </button>
            </div>
          </div>
        </article>
      {/each}
    </div>
  </div>
{/if}

{#if passphraseOverlay}
  <PassphrasePrompt standalone={false} />
{/if}
