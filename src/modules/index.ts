import { invoke } from "@tauri-apps/api/core";
import { lanModule } from "./lan";
import type { ClientModule } from "./types";

/** Every module of this build, in the order of the menu. */
export const clientModules: ClientModule[] = [lanModule];

export interface ModuleState {
  id: string;
  enabled: boolean;
}

export const listModules = (): Promise<ModuleState[]> => invoke("list_modules");
export const setModuleEnabled = (id: string, enabled: boolean): Promise<void> =>
  invoke("set_module_enabled", { id, enabled });
