import React, { useRef, useState } from "react";
import { AppWindow, FolderOpen, Plus, Search, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { convertFileSrc } from "@tauri-apps/api/core";
import { open as openFilePicker } from "@tauri-apps/plugin-dialog";
import { commands, type IgnoredApp, type KnownApp } from "@/bindings";
import { useKnownApps } from "../../hooks/useKnownApps";
import { useSettings } from "../../hooks/useSettings";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { SettingContainer } from "../ui/SettingContainer";
import { SettingsGroup } from "../ui/SettingsGroup";

interface IgnoredAppsProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

const AppIcon: React.FC<{ path: string | null }> = ({ path }) => {
  const [failed, setFailed] = useState(false);
  return path && !failed ? (
    <img
      src={convertFileSrc(path)}
      alt=""
      loading="lazy"
      onError={() => setFailed(true)}
      className="size-7 shrink-0 object-contain"
    />
  ) : (
    <AppWindow
      className="size-7 shrink-0 text-ink-3"
      strokeWidth={1.4}
      aria-hidden="true"
    />
  );
};

/** Every installed or open app to pick from, and a file for any other. */
const AppPicker: React.FC<{
  apps: KnownApp[];
  onPick: (app: IgnoredApp) => void;
  onClose: () => void;
}> = ({ apps, onPick, onClose }) => {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const searchRef = useRef<HTMLInputElement>(null!);

  const words = query.trim().toLowerCase();
  const found = apps.filter((app) => app.name.toLowerCase().includes(words));
  const sections = [
    {
      title: t("settings.general.ignoredApps.openNow"),
      apps: found.filter((app) => app.open),
    },
    {
      title: t("settings.general.ignoredApps.allApps"),
      apps: found.filter((app) => !app.open),
    },
  ].filter((section) => section.apps.length > 0);

  const pickFile = async () => {
    const path = await openFilePicker({ multiple: false, directory: false });
    if (path) onPick(await commands.getAppFromFile(path));
  };

  return (
    <Dialog
      open
      title={t("settings.general.ignoredApps.add")}
      closeLabel={t("common.close")}
      onOpenChange={(open) => !open && onClose()}
      initialFocusRef={searchRef}
      className="h-[560px] rounded-panel bg-card font-ui"
      contentClassName="flex-1"
      contentFades={false}
      footer={
        <Button
          variant="secondary"
          onClick={() => void pickFile()}
          className="inline-flex items-center gap-2"
        >
          <FolderOpen className="size-4" aria-hidden="true" />
          {t("settings.general.ignoredApps.chooseFile")}
        </Button>
      }
    >
      <label className="sticky top-0 z-10 flex h-11 items-center gap-2.5 rounded-control border border-edge bg-white px-3 text-ink-3 focus-within:border-logo-primary">
        <Search className="size-4 shrink-0" aria-hidden="true" />
        <input
          ref={searchRef}
          type="text"
          autoComplete="off"
          spellCheck={false}
          aria-label={t("settings.general.ignoredApps.search")}
          placeholder={t("settings.general.ignoredApps.search")}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && words && sections[0]) {
              onPick(sections[0].apps[0]);
            }
          }}
          className="h-full w-full min-w-0 bg-transparent text-body text-text outline-none placeholder:text-ink-3"
        />
      </label>
      {sections.length === 0 && (
        <p className="px-2 py-6 text-center text-sm text-ink-3">
          {t("common.noOptionsFound")}
        </p>
      )}
      {sections.map((section) => (
        <section key={section.title} className="pt-3">
          <h3 className="px-2 pb-1 text-small font-semibold text-ink-soft">
            {section.title}
          </h3>
          {section.apps.map((app) => (
            <button
              key={app.id}
              type="button"
              onClick={() => onPick(app)}
              className="flex min-h-11 w-full cursor-pointer items-center gap-3 rounded-control px-2 text-start text-body font-medium hover:bg-soft focus:outline-none focus-visible:ring-2 focus-visible:ring-logo-primary"
            >
              <AppIcon path={app.icon} />
              <span className="truncate">{app.name}</span>
            </button>
          ))}
        </section>
      ))}
    </Dialog>
  );
};

/**
 * Apps that keep the shortcut keys for themselves while they are in front.
 * Hidden where the desktop doesn't tell which app that is.
 */
export const IgnoredApps: React.FC<IgnoredAppsProps> = ({
  descriptionMode = "tooltip",
  grouped = false,
}) => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();
  const { known, refresh } = useKnownApps();
  const [picking, setPicking] = useState(false);
  const ignored = getSetting("ignored_apps") ?? [];

  if (!known) return null;

  const busy = isUpdating("ignored_apps");
  const isListed = (id: string) => ignored.some((other) => other.id === id);
  const pick = ({ id, name }: IgnoredApp) => {
    setPicking(false);
    if (!isListed(id))
      updateSetting("ignored_apps", [...ignored, { id, name }]);
  };

  return (
    <SettingsGroup>
      <div>
        <SettingContainer
          title={t("settings.general.ignoredApps.title")}
          description={t("settings.general.ignoredApps.description")}
          descriptionMode={descriptionMode}
          grouped={grouped}
        >
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              setPicking(true);
              refresh().catch(console.error); // what was opened since
            }}
            className="flex min-h-11 cursor-pointer items-center gap-2 rounded-card bg-logo-primary px-4 text-sm font-semibold text-[#EDF4EC] transition-colors hover:bg-logo-primary/85 focus:outline-none focus-visible:ring-2 focus-visible:ring-logo-primary focus-visible:ring-offset-2 disabled:opacity-50"
          >
            <Plus className="size-4" strokeWidth={2.2} aria-hidden="true" />
            {t("settings.general.ignoredApps.add")}
          </button>
        </SettingContainer>
        {ignored.length > 0 && (
          <div className="flex flex-wrap gap-2 px-5 pb-4">
            {ignored.map((app) => (
              <Button
                key={app.id}
                onClick={() =>
                  updateSetting(
                    "ignored_apps",
                    ignored.filter((other) => other.id !== app.id),
                  )
                }
                disabled={busy}
                variant="secondary"
                size="sm"
                className="inline-flex h-9 max-w-full items-center gap-2 rounded-full"
                aria-label={t("settings.general.ignoredApps.remove", {
                  app: app.name,
                })}
              >
                <span className="truncate">{app.name}</span>
                <X className="size-3.5 shrink-0" />
              </Button>
            ))}
          </div>
        )}
      </div>
      {picking && (
        <AppPicker
          apps={known.filter((app) => !isListed(app.id))}
          onPick={pick}
          onClose={() => setPicking(false)}
        />
      )}
    </SettingsGroup>
  );
};
