import type { Component } from "svelte";
import type { Readable } from "svelte/store";
import type { NspPackage } from "../lib/api";

/** What the client lends a module's section. */
export interface ModuleHost {
  mobile: boolean;
  packages: NspPackage[];
  packageTitle: (item: NspPackage) => string;
  packageSubtitle: (item: NspPackage) => string;
  formatSize: (bytes: number) => string;
  describeError: (cause: unknown) => string;
  reloadPackages: () => void;
}

/** What the client shows about a module outside its section. */
export interface ModuleStatus {
  /** Next to the name in the side rail. */
  badge?: string;
  /** On the narrow tab of a phone, where `badge` may not fit. */
  tabBadge?: string;
  /** One phrase for the status bar. */
  line?: string;
}

/** Each action does its work; the client then opens the module's section. */
export interface ModuleAction {
  label: string;
  run: () => void;
}

export interface ClientModule {
  /** The same id as in `src-tauri/src/modules/`. */
  id: string;
  title: string;
  /** For the tab of a phone. */
  shortTitle: string;
  description: string;
  /** Contents of a 24×24 stroked SVG. */
  icon: string;
  /** Stays mounted while the module is on, whatever section is on screen. */
  section: Component<{ host: ModuleHost }>;
  status: Readable<ModuleStatus>;
  /** For the command palette, asked for each time it opens. */
  commands?: () => ModuleAction[];
  /** A button beside the package list. */
  launch?: ModuleAction;
  /** A button in a package's panel; returns what to tell the person. */
  packageAction?: { label: string; run: (title: string) => string };
  /** The module was switched off; the Rust side has stopped already. */
  reset?: () => void;
}
