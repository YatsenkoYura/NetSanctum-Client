import { invoke } from "@tauri-apps/api/core";

export type ConnectionStatus =
  | "connected"
  | "disconnected"
  | "vault_locked"
  | "unreachable"
  | "credentials_invalid";

export interface ConnectionState {
  status: ConnectionStatus;
  node_url: string | null;
  node_name: string | null;
  message: string | null;
}

export interface NspPackage {
  container_id: string;
  file_path: string;
  is_sealed: boolean;
  file_size: number;
  file_mtime_ms: number;
  added_at: number;
  display_alias: string | null;
  node_origin: string | null;
  package_id: string | null;
  package_revision: number | null;
  package_title: string | null;
  module_id: string | null;
  module_title: string | null;
  root_url: string | null;
  runtime_sha256: string | null;
  is_unlocked: boolean;
  group_name: string | null;
}

export interface BootstrapState {
  connection: ConnectionState;
  vault_exists: boolean;
}

export interface ConnectRequest {
  node_url: string;
  master_token: string;
  vault_password: string;
  allow_insecure_http: boolean;
  remember_without_password: boolean;
}

export interface ModuleShortcutTarget {
  nodeOrigin: string;
  moduleId: string;
  moduleTitle: string;
  modulePath: string;
}

export function bootstrap(): Promise<BootstrapState> {
  return invoke("bootstrap");
}

export function diagnoseNode(nodeUrl: string, allowInsecureHttp: boolean): Promise<string[]> {
  return invoke("diagnose_node", { nodeUrl, allowInsecureHttp });
}

export function shortcutOnlineAvailable(nodeOrigin: string): Promise<boolean> {
  return invoke("shortcut_online_available", { nodeOrigin });
}

export function downloadPackage(manifestUrl: string, passphrase?: string): Promise<boolean> {
  return invoke("download_package", { manifestUrl, passphrase: passphrase ?? null });
}

export function connectNode(request: ConnectRequest): Promise<ConnectionState> {
  return invoke("connect_node", { request });
}

export function saveMobileSession(
  request: ConnectRequest,
  accessToken: string,
  expiresIn: number,
): Promise<ConnectionState> {
  return invoke("save_mobile_session", { request, accessToken, expiresIn });
}

export function disconnectNode(): Promise<ConnectionState> {
  return invoke("disconnect_node");
}

export function resetConnection(): Promise<ConnectionState> {
  return invoke("reset_connection");
}

export function unlockVault(password: string): Promise<ConnectionState> {
  return invoke("unlock_vault", { password });
}

export function unlockShortcut(password: string): Promise<ConnectionState> {
  return invoke("unlock_shortcut", { password });
}

export function openNode(): Promise<void> {
  return invoke("open_node");
}

export function openNodeModule(modulePath: string, newTab = false): Promise<void> {
  return invoke("open_node_module", { modulePath, newTab });
}

/** An open tab: on Android of the node view, on the desktop of the window. */
export interface OpenTab {
  id: number;
  title: string;
  /** On the desktop `node`, `package` or `module`; on Android already in words. */
  kind: string;
  shown: boolean;
  asleep: boolean;
}

/** The desktop's tabs, and the one in front if a page is shown. */
export interface TabListing {
  tabs: OpenTab[];
  active: number | null;
}

export function closeTab(id: number): Promise<void> {
  return invoke("close_tab", { id });
}

/** What a button of a page's header does, from the shell's tab strip. */
export function chromeAction(action: string): Promise<void> {
  return invoke("chrome_action", { action });
}

export function openTabs(): OpenTab[] {
  const tabs = (window as unknown as { __NETSANCTUM_TABS__?: OpenTab[] }).__NETSANCTUM_TABS__;
  return Array.isArray(tabs) ? tabs : [];
}

export function focusTab(id: number): Promise<boolean> {
  return invoke("focus_tab", { id });
}

export function showTabs(): Promise<void> {
  return invoke("show_tabs");
}

export function isMobile(): Promise<boolean> {
  return invoke("is_mobile");
}

export function createModuleShortcut(
  nodeOrigin: string,
  moduleId: string,
  moduleTitle: string,
  modulePath: string,
  name: string,
  iconText: string,
): Promise<void> {
  return invoke("create_module_shortcut", {
    nodeOrigin,
    moduleId,
    moduleTitle,
    modulePath,
    name,
    iconText,
  });
}

export function takeMobileShortcut(): Promise<ModuleShortcutTarget | null> {
  return invoke("take_mobile_shortcut");
}

export function listNspPackages(): Promise<NspPackage[]> {
  return invoke("list_nsp_packages");
}

export function deleteNspPackage(containerId: string): Promise<void> {
  return invoke("delete_nsp_package", { containerId });
}

export function renameNspPackage(containerId: string, alias: string): Promise<void> {
  return invoke("rename_nsp_package", { containerId, alias });
}

// An empty or null group takes the package out of any group.
export function setNspPackageGroup(containerId: string, group: string | null): Promise<void> {
  return invoke("set_nsp_package_group", { containerId, group });
}

export function renameNspGroup(from: string, to: string): Promise<void> {
  return invoke("rename_nsp_group", { from, to });
}

export function lockNspSession(containerId: string): Promise<void> {
  return invoke("lock_nsp_session", { containerId });
}

export function openNspOffline(containerId: string): Promise<void> {
  return invoke("open_nsp_offline", { containerId });
}

// Residual, stated at the call sites too: the passphrase crosses JS memory
// on its way to the backend. Ciphertext-at-rest and decrypt-on-serve hold
// regardless; a native OS password prompt is the follow-up that takes the
// WebView out of the phrase's path.
export function openSealedNspOffline(
  containerId: string,
  passphrase: string,
): Promise<void> {
  return invoke("open_sealed_nsp_offline", { containerId, passphrase });
}

// The passphrase is asked for and checked on the native side, in its own
// window. These wrappers move only the outcome: the phrase never passes through
// this shell.
export function openSealedNspPrompted(containerId: string, title: string): Promise<boolean> {
  return invoke("open_sealed_nsp_prompted", { containerId, title });
}

export interface ImportNspResult {
  status: "imported" | "already_present";
  package: NspPackage;
}

export function importNsp(sourcePath: string): Promise<ImportNspResult> {
  return invoke("import_nsp", { sourcePath });
}

// Android: the system picker, then import. `null` means the picker was dismissed.
export function importNspFromDevice(): Promise<ImportNspResult | null> {
  return invoke("import_nsp_from_device");
}

// Android: import the .nsp another app asked us to open, if one is waiting.
export function takeIncomingNsp(): Promise<ImportNspResult | null> {
  return invoke("take_incoming_nsp");
}

// Android: export into Download/NetSanctum (the save picker on Android 9 and
// older). Resolves with where the file went, or `null` when cancelled.
export function exportNspToDevice(
  containerId: string,
  fileName: string,
  seal: boolean,
): Promise<string | null> {
  return invoke("export_nsp_to_device", { containerId, fileName, seal });
}

// `seal` asks for a new passphrase in the dialog window and repacks an open
// package under it; a sealed package is always copied as it is.
export function exportNspPackage(
  containerId: string,
  destinationPath: string,
  seal: boolean,
): Promise<boolean> {
  return invoke("export_nsp_package", { containerId, destinationPath, seal });
}

export interface PassphrasePromptSpec {
  title: string;
  subtitle: string;
  submit_label: string;
  confirm: boolean;
  error: string | null;
  min_len: number | null;
}

export function passphrasePromptSpec(): Promise<PassphrasePromptSpec | null> {
  return invoke("passphrase_prompt_spec");
}

export function passphrasePromptSubmit(value: string): Promise<void> {
  return invoke("passphrase_prompt_submit", { value });
}

export function passphrasePromptCancel(): Promise<void> {
  return invoke("passphrase_prompt_cancel");
}

export function lockVault(): Promise<ConnectionState> {
  return invoke("lock_vault");
}

export interface NodeTheme {
  id: string;
  vars: Record<string, string>;
}

export function getTheme(): Promise<NodeTheme> {
  return invoke("get_theme");
}

export function showHome(): Promise<void> {
  return invoke("show_home");
}

export function navigateBack(): Promise<void> {
  return invoke("navigate_back");
}

export function hideToTray(): Promise<void> {
  return invoke("hide_to_tray");
}
