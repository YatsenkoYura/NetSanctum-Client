import { derived, get } from "svelte/store";
import { t } from "../../lib/i18n";
import type { ClientModule } from "../types";
import LanSection from "./LanSection.svelte";
import { exchangeOn, lanState } from "./state";

export const lanModule: ClientModule = {
  id: "lan",
  title: "Обмен по сети",
  shortTitle: "Обмен",
  description: "Передача пакетов, файлов и папок между устройствами в одной сети, без узла",
  icon: '<path d="M5 12.5a10 10 0 0 1 14 0M8.5 16a5 5 0 0 1 7 0M2 9a15 15 0 0 1 20 0"/><circle cx="12" cy="19.5" r=".8"/>',
  section: LanSection,
  status: derived([exchangeOn, lanState, t], ([on, lan, $t]) => {
    const session = lan?.session;
    const attention = Boolean(session?.incoming_offer) || Boolean(session && !session.paired && session.code);
    return {
      badge: attention ? "!" : on ? $t("вкл") : undefined,
      tabBadge: attention ? "!" : on ? "•" : undefined,
      line: !on ? $t("обмен выключен") : session?.paired ? $t("обмен с {name}", { name: session.peer_name }) : $t("обмен включён"),
    };
  }),
  commands: () => [
    {
      label: get(exchangeOn) ? "Выключить обмен по сети" : "Включить обмен по сети",
      run: () => exchangeOn.update((on) => !on),
    },
  ],
  launch: { label: "Обмен по сети", run: () => exchangeOn.set(true) },
  packageAction: {
    label: "Отправить по сети",
    run: (title) => {
      exchangeOn.set(true);
      return get(t)("Подключитесь к устройству и отправьте «{title}»", { title });
    },
  },
  reset: () => exchangeOn.set(false),
};
