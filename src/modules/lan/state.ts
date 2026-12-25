import { writable } from "svelte/store";
import type { LanStatus } from "./api";

/** The exchange is on: this device is visible to others. */
export const exchangeOn = writable(false);
export const lanState = writable<LanStatus | null>(null);
