import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, ChevronRight, Copy, TriangleAlert } from "lucide-react";
import { commands, events, type HistoryEntry } from "@/bindings";
import { useOsType } from "@/hooks/useOsType";
import { useReady } from "@/hooks/useReady";
import { useSettings } from "@/hooks/useSettings";
import { notify } from "@/stores/noticeStore";
import { formatDateTime } from "@/utils/dateFormat";
import { Keycaps } from "../shared/Keycaps";
import { copyToClipboard } from "../settings/history/clipboard";
import { SettingsGroup } from "../ui/SettingsGroup";
import type { SidebarSection } from "../Sidebar";

const SHOWN = 4;
// Some may hold no words, and those aren't listed.
const FETCHED = 12;

/** The last things said, newest first. */
const useLastSaid = () => {
  const [entries, setEntries] = useState<HistoryEntry[]>([]);
  useEffect(() => {
    const load = () =>
      commands
        .getHistoryEntries(null, FETCHED)
        .then((result) => {
          if (result.status === "ok") setEntries(result.data.entries);
        })
        .catch(console.error);
    void load();
    const unlisten = events.historyUpdatePayload.listen(() => void load());
    return () => {
      unlisten.then((off) => off());
    };
  }, []);
  return entries
    .filter((entry) => entry.transcription_text.trim())
    .slice(0, SHOWN);
};

const Said: React.FC<{ entry: HistoryEntry }> = ({ entry }) => {
  const { t, i18n } = useTranslation();
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    if (!(await copyToClipboard(entry.transcription_text))) {
      notify({ title: t("settings.history.copyError") });
      return;
    }
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  };
  const Icon = copied ? Check : Copy;
  return (
    <div className="flex items-start gap-3 py-3 ps-5 pe-2.5">
      <div className="min-w-0 flex-1">
        <p className="line-clamp-2 cursor-text text-[15px] leading-[21px] break-words select-text">
          {entry.transcription_text}
        </p>
        <p className="mt-0.5 text-small text-ink-soft">
          {formatDateTime(String(entry.timestamp), i18n.language)}
        </p>
      </div>
      <button
        type="button"
        onClick={copy}
        title={t("settings.history.copyToClipboard")}
        aria-label={t("settings.history.copyToClipboard")}
        className="flex size-10 shrink-0 cursor-pointer items-center justify-center rounded-control text-ink-soft hover:bg-soft hover:text-logo-primary focus:outline-none focus-visible:ring-2 focus-visible:ring-logo-primary"
      >
        <Icon size={18} />
      </button>
    </div>
  );
};

/** Whether Lipi is ready, the keys to use, a box to try them in, and what was said last. */
export const HomePage: React.FC<{
  onOpen: (section: SidebarSection) => void;
}> = ({ onOpen }) => {
  const { t } = useTranslation();
  const osType = useOsType();
  const { getSetting } = useSettings();
  const { ready, remote, label } = useReady();
  const said = useLastSaid();
  const bindings = getSetting("bindings") ?? {};
  const fix: SidebarSection = remote ? "server" : "models";
  const link =
    "flex cursor-pointer items-center gap-1 rounded-control px-2 py-1 text-small font-semibold text-ink-soft hover:text-text hover:underline focus:outline-none focus-visible:ring-2 focus-visible:ring-logo-primary";

  return (
    <div className="mx-auto grid w-full max-w-[1040px] items-start gap-6 min-[900px]:grid-cols-2">
      <div className="min-w-0 space-y-4">
        <SettingsGroup>
          <div className="flex items-center gap-3 px-5 py-4">
            <span
              className={`flex size-10 shrink-0 items-center justify-center rounded-full ${ready ? "bg-logo-primary text-[#EDF4EC]" : "bg-warning-wash text-warning"}`}
            >
              {ready ? <Check size={21} /> : <TriangleAlert size={20} />}
            </span>
            <h2 className="min-w-0 flex-1 font-display text-[20px] leading-[25px] font-semibold">
              {ready ? label : t("home.notReady")}
            </h2>
            {!ready && (
              <button
                type="button"
                onClick={() => onOpen(fix)}
                className={link}
              >
                {t(remote ? "sidebar.devices" : "sidebar.models")}
                <ChevronRight size={16} className="rtl:rotate-180" />
              </button>
            )}
          </div>
          {(["transcribe", "enter"] as const).map((id) => {
            const keys = [id, `${id}_second`]
              .map((one) => bindings[one]?.current_binding)
              .filter((binding) => !!binding);
            if (!keys.length) return null;
            const base = `settings.general.shortcut.bindings.${id}`;
            return (
              <div
                key={id}
                className="flex min-h-[64px] items-center justify-between gap-4 px-5 py-3"
              >
                <div className="min-w-0">
                  <h3 className="text-[15px] leading-[20px] font-semibold">
                    {t(`${base}.name`)}
                  </h3>
                  <p className="mt-0.5 text-small leading-[18px] text-ink-soft">
                    {t(`${base}.description`)}
                  </p>
                </div>
                <div className="flex shrink-0 flex-col items-end gap-1.5">
                  {keys.map((binding) => (
                    <Keycaps
                      key={binding}
                      binding={binding ?? ""}
                      osType={osType}
                    />
                  ))}
                </div>
              </div>
            );
          })}
        </SettingsGroup>
        <SettingsGroup>
          <label className="block px-5 py-4">
            <span className="text-[15px] font-semibold">
              {t("onboarding.try.title")}
            </span>
            <textarea
              rows={3}
              spellCheck={false}
              placeholder={t("onboarding.try.placeholder")}
              className="mt-2.5 block w-full resize-none rounded-card border border-edge bg-field px-3.5 py-2.5 text-[15px] leading-[21px] select-text placeholder:text-ink-3 focus:border-logo-primary focus:outline-none"
            />
          </label>
        </SettingsGroup>
      </div>
      <div className="min-w-0">
        <div className="mb-2 flex items-center justify-between ps-5">
          <h2 className="text-[15px] font-semibold">{t("home.lastSaid")}</h2>
          <button
            type="button"
            onClick={() => onOpen("history")}
            className={link}
          >
            {t("sidebar.history")}
            <ChevronRight size={16} className="rtl:rotate-180" />
          </button>
        </div>
        <SettingsGroup>
          {said.length ? (
            said.map((entry) => <Said key={entry.id} entry={entry} />)
          ) : (
            <p className="px-5 py-4 text-[15px] text-ink-soft">
              {t("settings.history.empty")}
            </p>
          )}
        </SettingsGroup>
      </div>
    </div>
  );
};
