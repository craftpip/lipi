import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "@/bindings";
import { Dropdown } from "@/components/ui/Dropdown";
import { useSettings } from "@/hooks/useSettings";

/** Whose models the page lists: this computer's, or those of the server (an empty name) or a computer through it. */
export type ModelsOn = { device: string } | null;

interface TranscribeOnProps {
  on: ModelsOn;
  setOn: (on: ModelsOn) => void;
}

const HERE = "here";
const valueOf = (on: ModelsOn) => (on ? `on:${on.device}` : HERE);

/** With a server set: where this computer's dictation runs, and whose models show. */
export const TranscribeOn: React.FC<TranscribeOnProps> = ({ on, setOn }) => {
  const { t } = useTranslation();
  const { getSetting, refreshSettings } = useSettings();
  const device = getSetting("transcribe_on_device") ?? "";
  const chosen: ModelsOn = getSetting("transcribe_on_server")
    ? { device }
    : null;

  const [online, setOnline] = useState<string[]>([]);
  useEffect(() => {
    const ask = async () => {
      const result = await commands.getModelDevices();
      if (result.status === "ok") setOnline(result.data);
    };
    void ask();
    const timer = setInterval(() => void ask(), 10_000);
    return () => clearInterval(timer);
  }, []);
  // The chosen computer stays listed while it is away.
  const devices = [...new Set([...online, ...(device ? [device] : [])])].sort();
  const places: ModelsOn[] = [
    { device: "" },
    ...devices.map((name) => ({ device: name })),
    null,
  ];

  const choose = async (place: ModelsOn) => {
    await commands.changeTranscribeOn(place !== null, place?.device ?? "");
    await refreshSettings();
    setOn(place);
  };

  return (
    <div className="mb-[12px] flex flex-none flex-col gap-[12px] px-[12px]">
      <div className="flex items-center justify-between gap-[12px]">
        <div className="min-w-0">
          <p className="text-sm font-medium">
            {t("settings.models.transcribeOn.title")}
          </p>
          <p className="text-small text-ink-3">
            {t("settings.models.transcribeOn.description")}
          </p>
        </div>
        <Dropdown
          className="w-[270px] shrink-0"
          tone="neutral"
          selectedValue={valueOf(chosen)}
          onSelect={(value) =>
            void choose(places.find((p) => valueOf(p) === value) ?? null)
          }
          options={places.map((place) => ({
            value: valueOf(place),
            label: !place
              ? t("settings.models.transcribeOn.here")
              : place.device
                ? t("settings.models.transcribeOn.device", {
                    device: place.device,
                  })
                : t("settings.models.transcribeOn.server"),
          }))}
        />
      </div>
      <div
        role="tablist"
        aria-label={t("settings.models.title")}
        className="flex gap-[4px] rounded-control bg-wash p-[4px]"
      >
        {places.map((place) => {
          const shown = valueOf(on) === valueOf(place);
          return (
            <button
              key={valueOf(place)}
              type="button"
              role="tab"
              aria-selected={shown}
              onClick={() => setOn(place)}
              className={`h-[28px] min-w-0 flex-1 cursor-pointer truncate rounded-[7px] px-[8px] text-small font-semibold focus:outline-none focus-visible:ring-1 focus-visible:ring-logo-primary ${shown ? "bg-line text-text" : "text-ink-3 hover:text-text"}`}
            >
              {!place
                ? t("settings.models.server.tabHere")
                : place.device || t("settings.models.server.tab")}
            </button>
          );
        })}
      </div>
    </div>
  );
};
