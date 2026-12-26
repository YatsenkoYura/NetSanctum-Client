import { writable } from "svelte/store";
import type { DevicesStatus } from "./api";

export const devicesState = writable<DevicesStatus | null>(null);
