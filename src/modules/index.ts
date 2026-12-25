import { invoke } from "@tauri-apps/api/core";
import { lanModule } from "./lan";
import type { ClientModule } from "./types";

/** Every module compiled into this build, in the order of the menu. */
export const clientModules: ClientModule[] = [lanModule];

export type ModulePermission = "storage";

export interface ModuleState {
  id: string;
  enabled: boolean;
  /** Null for a module compiled into the client. */
  installed: {
    title: string;
    description: string;
    version: string;
    /** What it asks for, and what of that the person has switched on. */
    permissions: ModulePermission[];
    granted: ModulePermission[];
    broken: boolean;
  } | null;
}

/** A module installed from a file: pages in a separate view, not a section. */
export type InstalledModule = ModuleState & { installed: NonNullable<ModuleState["installed"]> };

export interface ModuleOffer {
  id: string;
  title: string;
  description: string;
  version: string;
  permissions: ModulePermission[];
  installed_version: string | null;
}

export const permissionText: Record<ModulePermission, { title: string; detail: string }> = {
  storage: {
    title: "Хранить свои данные",
    detail: "Записи модуля на этом устройстве, до 256 МиБ. Данные других модулей, пакеты и файлы ему не видны.",
  },
};

export const listModules = (): Promise<ModuleState[]> => invoke("list_modules");
export const setModuleEnabled = (id: string, enabled: boolean): Promise<void> =>
  invoke("set_module_enabled", { id, enabled });
/** Check a module file. On Android the system picker opens and `path` is not used. */
export const offerModule = (path: string | null): Promise<ModuleOffer | null> => invoke("offer_module", { path });
export const answerModuleOffer = (id: string, accept: boolean): Promise<void> =>
  invoke("answer_module_offer", { id, accept });
export const uninstallModule = (id: string, withData: boolean): Promise<void> =>
  invoke("uninstall_module", { id, withData });
export const setModulePermission = (id: string, permission: ModulePermission, allowed: boolean): Promise<void> =>
  invoke("set_module_permission", { id, permission, allowed });
export const openModule = (id: string): Promise<void> => invoke("open_module", { id });
