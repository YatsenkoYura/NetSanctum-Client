import { derived } from "svelte/store";
import { t } from "../../lib/i18n";
import type { ClientModule } from "../types";
import DevicesSection from "./DevicesSection.svelte";
import { devicesState } from "./state";

export const devicesModule: ClientModule = {
  id: "devices",
  title: "Мои устройства",
  shortTitle: "Устройства",
  description: "Связь между вашими устройствами в одной сети: что с ними и что на них играет, с управлением",
  icon: '<rect x="2.5" y="5" width="13" height="10" rx="1.5"/><path d="M6 19h6M9 15v4"/><rect x="17" y="9" width="5" height="10" rx="1.2"/>',
  section: DevicesSection,
  status: derived([devicesState, t], ([state, $t]) => {
    if (!state?.on) return {};
    const online = state.devices.filter((device) => device.online).length;
    return {
      badge: state.pairing ? "!" : online ? String(online) : undefined,
      tabBadge: state.pairing ? "!" : online ? "•" : undefined,
      line: online ? $t("устройств на связи: {n}", { n: online }) : undefined,
    };
  }),
  reset: () => devicesState.set(null),
};
