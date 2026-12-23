import React from "react";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { HistoryLimit } from "../HistoryLimit";
import { RecordingRetentionPeriodSelector } from "../RecordingRetentionPeriod";

/** How much history is kept, and for how long. */
export const HistoryLimitSettings: React.FC = () => (
  <div className="max-w-3xl w-full mx-auto">
    <SettingsGroup>
      <HistoryLimit descriptionMode="tooltip" grouped={true} />
      <RecordingRetentionPeriodSelector
        descriptionMode="tooltip"
        grouped={true}
      />
    </SettingsGroup>
  </div>
);
