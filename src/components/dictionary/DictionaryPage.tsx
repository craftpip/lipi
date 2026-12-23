import React from "react";
import { SettingsGroup } from "../ui/SettingsGroup";
import { CustomWords } from "../settings/CustomWords";

/** The names and words Lipi should spell your way. */
export const DictionaryPage: React.FC = () => (
  <div className="mx-auto w-full max-w-3xl">
    <SettingsGroup>
      <CustomWords descriptionMode="inline" grouped />
    </SettingsGroup>
  </div>
);
