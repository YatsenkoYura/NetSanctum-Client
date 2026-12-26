import { invoke } from "@tauri-apps/api/core";

/** What a trusted device may do here. The core decides by it, `store.rs`. */
export type Right = "info" | "media";

export interface Device {
  id: string;
  name: string;
  /** What this device lets it do. */
  allows: Right[];
  online: boolean;
}

export interface DevicesStatus {
  on: boolean;
  name: string;
  adding: boolean;
  nearby: { id: string; name: string }[];
  pairing: { name: string; code: string; confirmed: boolean } | null;
  devices: Device[];
  notice: string | null;
}

export interface Media {
  /** Null when something plays and the system does not say what. */
  app: string | null;
  title: string | null;
  artist: string | null;
  playing: boolean;
  /** Seconds. */
  position: number | null;
  duration: number | null;
  /** Percent. */
  volume: number | null;
}

export interface RemoteState {
  platform: string;
  version: string;
  /** What the other device lets this one do. */
  allows: Right[];
  info: {
    model: string | null;
    battery: number | null;
    charging: boolean;
    storage_free: number | null;
    storage_total: number | null;
  } | null;
  media: Media | null;
}

export type MediaCommand =
  | { act: "play" | "pause" | "next" | "previous" }
  | { act: "seek" | "volume"; value: number };

/** What Android still has to be told by the person. */
export interface Needs { titles: boolean; battery: boolean }

export const devicesStatus = (): Promise<DevicesStatus> => invoke("devices_status");
export const devicesStart = (): Promise<DevicesStatus> => invoke("devices_start");
export const devicesStop = (): Promise<void> => invoke("devices_stop");
export const devicesAdd = (on: boolean): Promise<void> => invoke("devices_add", { on });
export const devicesConnect = (id: string): Promise<void> => invoke("devices_connect", { id });
export const devicesConfirm = (): Promise<void> => invoke("devices_confirm");
export const devicesRefuse = (): Promise<void> => invoke("devices_refuse");
export const devicesAllow = (id: string, right: Right, allowed: boolean): Promise<void> =>
  invoke("devices_allow", { id, right, allowed });
export const devicesForget = (id: string): Promise<void> => invoke("devices_forget", { id });
export const devicesRename = (name: string): Promise<void> => invoke("devices_rename", { name });
export const deviceState = (id: string): Promise<RemoteState> =>
  invoke("devices_ask", { id, action: { do: "state" } });
export const deviceMedia = (id: string, command: MediaCommand): Promise<void> =>
  invoke("devices_ask", { id, action: { do: "media", command } });
/** Android: what is missing; with `open`, the system's page for it opens. */
export const devicesNeeds = (open?: keyof Needs): Promise<Needs> =>
  invoke("devices_settings", { open: open ?? null });
