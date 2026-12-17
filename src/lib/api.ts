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

export function openNodeModule(modulePath: string): Promise<void> {
  return invoke("open_node_module", { modulePath });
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

export interface DriveMount { node_origin:string; workspace_id:number; workspace_title:string; local_path:string; base_revision:number; last_synced_at:string|null }
export interface DriveChange { relative_path:string; action:string; local_sha256:string|null; remote_sha256:string|null; remote_revision:number|null }
export interface DriveMirrorPreview { files_to_copy:number; folders_to_create:number; files_to_replace:number; folders_to_replace:number; files_to_delete:number; folders_to_delete:number }
export interface DriveSyncPlan { changes:DriveChange[]; conflicts:DriveChange[]; head_revision:number; local_changes:number; remote_changes:number; snapshot_id:string; mirror_pc_to_server:DriveMirrorPreview; mirror_server_to_pc:DriveMirrorPreview }
export type DriveMirrorDirection = "server_to_pc" | "pc_to_server";
export interface DriveMirrorSummary { direction:DriveMirrorDirection; copied_files:number; replaced_files:number; deleted_files:number; created_folders:number; replaced_folders:number; deleted_folders:number; head_revision:number }
export const listDriveMounts = ():Promise<DriveMount[]> => invoke("list_drive_mounts");
export const bindDriveWorkspace = (workspaceId:number,workspaceTitle:string,localPath:string):Promise<void> => invoke("bind_drive_workspace",{workspaceId,workspaceTitle,localPath});
export const unlinkDriveWorkspace = (nodeOrigin:string,workspaceId:number):Promise<void> => invoke("unlink_drive_workspace",{nodeOrigin,workspaceId});
export const planDriveSync = (nodeOrigin:string,workspaceId:number):Promise<DriveSyncPlan> => invoke("plan_drive_sync",{nodeOrigin,workspaceId});

export function executeDriveSync(nodeOrigin:string,workspaceId:number,resolutions:Record<string,"KeepLocal"|"KeepRemote"|"KeepBoth">):Promise<{pushed:number;pulled:number;deleted:number;head_revision:number}> { return invoke("execute_drive_sync",{nodeOrigin,workspaceId,resolutions}); }
export const mirrorDriveWorkspace = (nodeOrigin:string,workspaceId:number,direction:DriveMirrorDirection,expectedSnapshot:string):Promise<DriveMirrorSummary> => invoke("mirror_drive_workspace",{nodeOrigin,workspaceId,direction,expectedSnapshot});

export interface LanPeer { id: string; name: string; address: string; port: number }
export interface LanSession {
  peer_name: string;
  code: string;
  confirmed: boolean;
  paired: boolean;
  /** The other device takes plain files (older versions only packages). */
  peer_files: boolean;
  /** `files` > 0 for plain files, with the first few paths in `sample`. */
  incoming_offer: { title: string; size: number; sealed: boolean; files: number; sample: string[] } | null;
  waiting_title: string | null;
  transfer: {
    title: string;
    incoming: boolean;
    done: number;
    total: number;
    file: string | null;
    index: number;
    count: number;
  } | null;
  notice: string | null;
}
export interface LanStatus {
  enabled: boolean;
  device_name: string;
  address: string | null;
  discovery: boolean;
  peers: LanPeer[];
  session: LanSession | null;
  notice: string | null;
}
export const lanStart = (): Promise<LanStatus> => invoke("lan_start");
export const lanStop = (): Promise<void> => invoke("lan_stop");
export const lanStatus = (): Promise<LanStatus> => invoke("lan_status");
export const lanConnect = (address: string): Promise<void> => invoke("lan_connect", { address });
export const lanConfirm = (): Promise<void> => invoke("lan_confirm");
export const lanSend = (containerId: string): Promise<void> => invoke("lan_send", { containerId });
export const lanSendFiles = (paths: string[]): Promise<void> => invoke("lan_send_files", { paths });
/** Android: pick documents with the system picker and send them. */
export const lanSendDeviceFiles = (): Promise<boolean> => invoke("lan_send_device_files");
/** Accepted files go to `folder`, or to Downloads/NetSanctum when it is left out. */
export const lanAnswer = (accept: boolean, folder?: string): Promise<void> =>
  invoke("lan_answer", { accept, folder: folder ?? null });
export const lanDisconnect = (): Promise<void> => invoke("lan_disconnect");
