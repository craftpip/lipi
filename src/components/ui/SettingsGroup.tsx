import React from "react";

interface SettingsGroupProps {
  title?: string;
  description?: string;
  children: React.ReactNode;
}

export const SettingsGroup: React.FC<SettingsGroupProps> = ({
  title,
  description,
  children,
}) => {
  return (
    <div className="space-y-2">
      {title && (
        <div className="px-5">
          <h2 className="text-[15px] font-semibold">{title}</h2>
          {description && (
            <p className="text-small leading-[18px] text-ink-soft mt-0.5">
              {description}
            </p>
          )}
        </div>
      )}
      <div className="bg-card border border-line rounded-panel overflow-visible">
        <div className="divide-y divide-line">{children}</div>
      </div>
    </div>
  );
};
