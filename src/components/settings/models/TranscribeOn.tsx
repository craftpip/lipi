import React from "react";
import { useTranslation } from "react-i18next";
import { commands } from "@/bindings";
import { Dropdown } from "@/components/ui/Dropdown";
import { useSettings } from "@/hooks/useSettings";

/** Whose models the page lists. */
export type ModelsOn = "server" | "here";

interface TranscribeOnProps {
  on: ModelsOn;
  setOn: (on: ModelsOn) => void;
}

/** With a server set: where this computer's dictation runs, and whose models show. */
export const TranscribeOn: React.FC<TranscribeOnProps> = ({ on, setOn }) => {
  const { t } = useTranslation();
  const { getSetting, refreshSettings } = useSettings();
  const chosen = getSetting("transcribe_on_server") ? "server" : "here";

  const choose = async (value: string) => {
    await commands.changeTranscribeOnServer(value === "server");
    await refreshSettings();
    setOn(value === "server" ? "server" : "here");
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
          selectedValue={chosen}
          onSelect={(value) => void choose(value)}
          options={[
            {
              value: "server",
              label: t("settings.models.transcribeOn.server"),
            },
            { value: "here", label: t("settings.models.transcribeOn.here") },
          ]}
        />
      </div>
      <div
        role="tablist"
        aria-label={t("settings.models.title")}
        className="grid grid-cols-2 gap-[4px] rounded-control bg-wash p-[4px]"
      >
        {(["server", "here"] as const).map((option) => (
          <button
            key={option}
            type="button"
            role="tab"
            aria-selected={on === option}
            onClick={() => setOn(option)}
            className={`h-[28px] cursor-pointer rounded-[7px] text-small font-semibold focus:outline-none focus-visible:ring-1 focus-visible:ring-logo-primary ${on === option ? "bg-line text-text" : "text-ink-3 hover:text-text"}`}
          >
            {t(
              option === "server"
                ? "settings.models.server.tab"
                : "settings.models.server.tabHere",
            )}
          </button>
        ))}
      </div>
    </div>
  );
};
