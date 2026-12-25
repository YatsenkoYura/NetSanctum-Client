import { invoke } from "@tauri-apps/api/core";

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
