import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { commands, type ServerStatus } from "@/bindings";
import { useSettings } from "@/hooks/useSettings";
import { useModelStore } from "@/stores/modelStore";

/** Whether dictation can run, and where it does. */
export const useReady = () => {
  const { t } = useTranslation();
  const { getSetting } = useSettings();
  const currentModel = useModelStore((s) => s.currentModel);
  const remote = getSetting("transcribe_on_server") ?? false;
  const device = getSetting("transcribe_on_device") ?? "";
  // Forwarding to another server has no link to watch: it's asked at each take.
  const linked = !!getSetting("server_hub")?.url.trim();
  const [link, setLink] = useState<ServerStatus["hub_link"]>(null);

  useEffect(() => {
    if (!remote) return;
    commands
      .getServerStatus()
      .then((status) => setLink(status.hub_link))
      .catch(console.error);
    const off = listen<ServerStatus>("server-status-changed", (event) =>
      setLink(event.payload.hub_link),
    );
    return () => {
      off.then((unlisten) => unlisten());
    };
  }, [remote]);

  return {
    ready: remote
      ? linked
        ? link === "connected"
        : !!getSetting("server_upstream")?.url.trim()
      : !!currentModel,
    remote,
    label: remote
      ? t("pageHeader.readyOn", {
          place: device || t("settings.models.server.tab"),
        })
      : t("pageHeader.readyHere"),
  };
};
