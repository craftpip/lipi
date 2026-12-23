import React from "react";
import { useTranslation } from "react-i18next";
import { useSettings } from "../../hooks/useSettings";
import type { ShortcutActivation } from "@/bindings";

interface OptionProps {
  title: string;
  description: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}

/** One thing a shortcut does, ticked when it does it. */
const Option: React.FC<OptionProps> = ({
  title,
  description,
  checked,
  disabled = false,
  onChange,
}) => (
  <label
    className={`flex min-h-[60px] items-center gap-4 px-5 py-3 ${disabled ? "" : "cursor-pointer"}`}
  >
    <input
      type="checkbox"
      className={`h-5 w-5 shrink-0 accent-logo-primary focus-visible:ring-2 focus-visible:ring-logo-primary ${disabled ? "opacity-60" : "cursor-pointer"}`}
      checked={checked}
      disabled={disabled}
      onChange={(event) => onChange(event.target.checked)}
    />
    <span className="min-w-0">
      <span className="block text-[15px] leading-[20px] font-semibold">
        {title}
      </span>
      <span className="mt-0.5 block text-small leading-[18px] text-ink-soft">
        {description}
      </span>
    </span>
  </label>
);

/** How the talk shortcut listens: held, tapped, or both. */
export const TalkOptions: React.FC = () => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();
  const activation = getSetting("shortcut_activation") ?? "hold_or_toggle";
  const hold = activation !== "toggle";
  const tap = activation !== "push_to_talk";
  const busy = isUpdating("shortcut_activation");

  const change = (hold: boolean, tap: boolean) => {
    const next: ShortcutActivation =
      hold && tap ? "hold_or_toggle" : hold ? "push_to_talk" : "toggle";
    updateSetting("shortcut_activation", next);
  };

  // One of the two always stays on: without both the shortcut does nothing.
  return (
    <>
      <Option
        title={t("settings.general.shortcutOptions.talkHold.title")}
        description={t("settings.general.shortcutOptions.talkHold.description")}
        checked={hold}
        disabled={busy || !tap}
        onChange={(checked) => change(checked, tap)}
      />
      <Option
        title={t("settings.general.shortcutOptions.talkTap.title")}
        description={t("settings.general.shortcutOptions.talkTap.description")}
        checked={tap}
        disabled={busy || !hold}
        onChange={(checked) => change(hold, checked)}
      />
    </>
  );
};

/** What the Enter shortcut does besides pressing Enter. */
export const EnterOptions: React.FC = () => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();
  return (
    <>
      <Option
        title={t("settings.general.shortcutOptions.enterHold.title")}
        description={t(
          "settings.general.shortcutOptions.enterHold.description",
        )}
        checked={getSetting("enter_hold") ?? true}
        disabled={isUpdating("enter_hold")}
        onChange={(checked) => updateSetting("enter_hold", checked)}
      />
      <Option
        title={t("settings.general.shortcutOptions.enterKeepsListening.title")}
        description={t(
          "settings.general.shortcutOptions.enterKeepsListening.description",
        )}
        checked={getSetting("enter_keeps_listening") ?? true}
        disabled={isUpdating("enter_keeps_listening")}
        onChange={(checked) => updateSetting("enter_keeps_listening", checked)}
      />
    </>
  );
};
