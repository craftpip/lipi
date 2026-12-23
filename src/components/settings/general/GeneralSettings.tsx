import React from "react";
import { type } from "@tauri-apps/plugin-os";
import { ShortcutInput } from "../ShortcutInput";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { EnterOptions, TalkOptions } from "../ShortcutOptions";

export const GeneralSettings: React.FC = () => {
  const isLinux = type() === "linux";
  return (
    <div className="max-w-3xl w-full mx-auto space-y-6">
      <SettingsGroup>
        <ShortcutInput
          shortcutId="transcribe"
          descriptionMode="inline"
          grouped={true}
        />
        <ShortcutInput
          shortcutId="transcribe_second"
          descriptionMode="inline"
          grouped={true}
        />
        <TalkOptions />
      </SettingsGroup>
      <SettingsGroup>
        <ShortcutInput
          shortcutId="enter"
          descriptionMode="inline"
          grouped={true}
        />
        <ShortcutInput
          shortcutId="enter_second"
          descriptionMode="inline"
          grouped={true}
        />
        <EnterOptions />
      </SettingsGroup>
      {/* Cancel shortcut remains hidden on Linux because of dynamic shortcut instability. */}
      {!isLinux && (
        <SettingsGroup>
          <ShortcutInput
            shortcutId="cancel"
            descriptionMode="inline"
            grouped={true}
          />
        </SettingsGroup>
      )}
    </div>
  );
};
