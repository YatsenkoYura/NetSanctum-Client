import { invoke } from "@tauri-apps/api/core";
import { devicesModule } from "./devices";
import { lanModule } from "./lan";
import type { ClientModule } from "./types";

/** Every module compiled into this build, in the order of the menu. */
export const clientModules: ClientModule[] = [lanModule, devicesModule];

/** One line of the standard. It is written in the core, `permissions.rs`. */
export interface PermissionInfo {
  id: string;
  group: string;
  title: string;
  detail: string;
  /** It can lose the person's data or show what is private. */
  danger: boolean;
  supported: boolean;
}

export const permissionGroups: Record<string, string> = {
  node: "Узел",
  packages: "Пакеты NSP",
  files: "Файлы",
  network: "Сеть",
  device: "Устройство",
  system: "Система",
  own: "Свои данные",
};

/** A permission a module asks for. */
export interface AskedPermission {
  id: string;
  /** Why, in the words of its author. */
  reason: string;
  granted: boolean;
  /** Seconds since 1970, to within a minute. */
  last_used: number | null;
}

export interface ModuleState {
  id: string;
  enabled: boolean;
  /** Null for a module compiled into the client. */
  installed: {
    title: string;
    description: string;
    version: string;
    permissions: AskedPermission[];
    /** Where on the node it goes with the permissions for it. */
    node: string[];
    /** The sites it reaches with `internet`. */
    internet: string[];
    /** Why the last exchange of its records with the node failed. */
    sync_error: string | null;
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
  /** By name, with the reason for each. */
  permissions: Record<string, string>;
  installed_version: string | null;
}

/** Every permission there is, in the order to show them. */
export const listPermissions = (): Promise<PermissionInfo[]> => invoke("module_permissions");
export const listModules = (): Promise<ModuleState[]> => invoke("list_modules");
export const setModuleEnabled = (id: string, enabled: boolean): Promise<void> =>
  invoke("set_module_enabled", { id, enabled });
/** Check a module file. On Android the system picker opens and `path` is not used. */
export const offerModule = (path: string | null): Promise<ModuleOffer | null> => invoke("offer_module", { path });
export const answerModuleOffer = (id: string, accept: boolean): Promise<void> =>
  invoke("answer_module_offer", { id, accept });
export const uninstallModule = (id: string, withData: boolean): Promise<void> =>
  invoke("uninstall_module", { id, withData });
export const setModulePermission = (id: string, permission: string, allowed: boolean): Promise<void> =>
  invoke("set_module_permission", { id, permission, allowed });
export const openModule = (id: string): Promise<void> => invoke("open_module", { id });
