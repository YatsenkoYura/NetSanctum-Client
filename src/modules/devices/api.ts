import { invoke } from "@tauri-apps/api/core";
import type { Act, Answer } from "./mirror";

/** What a trusted device may do here. The core decides by it, `store.rs`. */
export type Right = "info" | "media" | "tabs" | "microphone" | "camera" | "speaker";

export interface Device {
  id: string;
  name: string;
  /** What this device lets it do. */
  allows: Right[];
  online: boolean;
  /** It announces itself on the network now. */
  heard: boolean;
  /** Why there is no link, as far as is known. */
  trouble: string | null;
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

export interface RemoteTab {
  id: number;
  title: string;
  kind: string;
  /** On the screen there. */
  shown: boolean;
  asleep: boolean;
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
  /** Null when not allowed, or where the client has no tabs to share. Absent in 4.0.0-beta.4. */
  tabs?: RemoteTab[] | null;
  /** What it can give right now; null when not allowed or not possible there. */
  senses?: Senses | null;
}

export interface Senses { microphone: boolean; camera: boolean; speaker: boolean }

/** `say`: 16-bit mono at 16 kHz, base64, up to half a second. */
export type Voice = { voice: "ring" | "stop" } | { voice: "say"; sound: string };

/** `after` of the next question is `next` of the last answer. */
export type Sense =
  | { sense: "listen"; after?: number | null; stop?: boolean }
  | { sense: "look"; after?: number; front?: boolean; stop?: boolean };

/** 16-bit mono, base64. */
export interface Sound { rate: number; next: number; sound: string }
/** JPEG, base64, to be turned clockwise. No picture: nothing newer yet. */
export interface Picture { next: number; turn?: number; picture?: string }

export type MediaCommand =
  | { act: "play" | "pause" | "next" | "previous" }
  | { act: "seek" | "volume"; value: number };

/** What Android still has to be told by the person. */
export interface Needs { titles: boolean; battery: boolean; senses: boolean }

export const devicesStatus = (): Promise<DevicesStatus> => invoke("devices_status");
/** Try every device again now. */
export const devicesLook = (): Promise<void> => invoke("devices_look");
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
export const deviceTab = (id: string, tab: number, command: "show" | "close"): Promise<void> =>
  invoke("devices_ask", { id, action: { do: "tab", tab, command } });
export const deviceMirror = (
  id: string,
  tab: number,
  question: { viewer: string; epoch: string; seq: number; acts: Act[]; want: number[] },
): Promise<Answer> => invoke("devices_ask", { id, action: { do: "mirror", tab, question } });
export const deviceVoice = (id: string, voice: Voice): Promise<void> =>
  invoke("devices_ask", { id, action: { do: "voice", voice } });
export const deviceSense = <T>(id: string, question: Sense): Promise<T> =>
  invoke("devices_ask", { id, action: { do: "sense", question } });
/** Android: what is missing; with `open`, the system's page for it opens. */
export const devicesNeeds = (open?: keyof Needs): Promise<Needs> =>
  invoke("devices_settings", { open: open ?? null });
