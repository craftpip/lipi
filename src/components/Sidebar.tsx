import React from "react";
import { useTranslation } from "react-i18next";
import {
  AppWindow,
  BookOpen,
  Cpu,
  FlaskConical,
  History,
  House,
  Info,
  Keyboard,
  Languages,
  Mic,
  Network,
  Settings,
  SlidersHorizontal,
  Sparkles,
  Timer,
} from "lucide-react";
import LipiMark from "./icons/LipiMark";
import { useKnownApps } from "../hooks/useKnownApps";
import { useSettings } from "../hooks/useSettings";
import {
  GeneralSettings,
  SoundSettings,
  AdvancedSettings,
  HistorySettings,
  HistoryLimitSettings,
  AboutSettings,
  IgnoredApps,
  LanguageSettings,
  PostProcessingSettings,
  ModelsSettings,
  ServerSettings,
} from "./settings";
import { DictionaryPage } from "./dictionary/DictionaryPage";

export type SidebarSection = keyof typeof SECTIONS_CONFIG;

interface IconProps {
  width?: number | string;
  height?: number | string;
  size?: number | string;
  className?: string;
  [key: string]: any;
}

interface SectionConfig {
  labelKey: string;
  icon: React.ComponentType<IconProps>;
  /** `null` when App renders the section itself, with its handlers. */
  component: React.ComponentType | null;
  /** A tab of its own; the others are listed on the Settings tab. */
  tab?: true;
  enabled: (settings: any, hasKnownApps: boolean) => boolean;
}

const IgnoredAppsSettings: React.FC = () => (
  <div className="mx-auto w-full max-w-3xl">
    <IgnoredApps descriptionMode="inline" grouped={true} />
  </div>
);

export const SECTIONS_CONFIG = {
  home: {
    labelKey: "sidebar.home",
    icon: House,
    component: null,
    tab: true,
    enabled: () => true,
  },
  history: {
    labelKey: "sidebar.history",
    icon: History,
    component: HistorySettings,
    tab: true,
    enabled: () => true,
  },
  dictionary: {
    labelKey: "sidebar.dictionary",
    icon: BookOpen,
    component: DictionaryPage,
    tab: true,
    enabled: () => true,
  },
  general: {
    labelKey: "sidebar.shortcuts",
    icon: Keyboard,
    component: GeneralSettings,
    enabled: () => true,
  },
  ignoredApps: {
    labelKey: "sidebar.ignoredApps",
    icon: AppWindow,
    component: IgnoredAppsSettings,
    enabled: (_, hasKnownApps) => hasKnownApps,
  },
  sound: {
    labelKey: "settings.sound.title",
    icon: Mic,
    component: SoundSettings,
    enabled: () => true,
  },
  models: {
    labelKey: "sidebar.models",
    icon: Cpu,
    component: ModelsSettings,
    enabled: () => true,
  },
  languages: {
    labelKey: "settings.languages.title",
    icon: Languages,
    component: LanguageSettings,
    enabled: () => true,
  },
  server: {
    labelKey: "sidebar.devices",
    icon: Network,
    component: ServerSettings,
    enabled: () => true,
  },
  historyLimits: {
    labelKey: "sidebar.history",
    icon: Timer,
    component: HistoryLimitSettings,
    enabled: () => true,
  },
  advanced: {
    labelKey: "sidebar.advanced",
    icon: SlidersHorizontal,
    component: AdvancedSettings,
    enabled: () => true,
  },
  postprocessing: {
    labelKey: "sidebar.postProcessing",
    icon: Sparkles,
    component: PostProcessingSettings,
    enabled: (settings) => settings?.post_process_enabled ?? false,
  },
  debug: {
    labelKey: "sidebar.debug",
    icon: FlaskConical,
    component: null,
    enabled: (settings) => settings?.debug_mode ?? false,
  },
  about: {
    labelKey: "sidebar.about",
    icon: Info,
    component: AboutSettings,
    enabled: () => true,
  },
} as const satisfies Record<string, SectionConfig>;

const SECTIONS = Object.entries(SECTIONS_CONFIG).map(([id, config]) => ({
  id: id as SidebarSection,
  ...(config as SectionConfig),
}));

/** Whether [section] is on the Settings tab. */
export const isSetting = (section: SidebarSection) =>
  !(SECTIONS_CONFIG[section] as SectionConfig).tab;

interface SidebarProps {
  activeSection: SidebarSection;
  onSectionChange: (section: SidebarSection) => void;
}

const Tab: React.FC<{
  label: string;
  icon: React.ComponentType<IconProps>;
  active: boolean;
  onClick: () => void;
}> = ({ label, icon: Icon, active, onClick }) => (
  <button
    type="button"
    aria-current={active ? "page" : undefined}
    onClick={onClick}
    className="group flex w-full shrink-0 cursor-pointer flex-col items-center gap-1 text-center text-small leading-[18px] font-semibold focus:outline-none"
  >
    <span
      className={`flex h-[34px] w-[64px] items-center justify-center rounded-full transition-colors group-focus-visible:ring-2 group-focus-visible:ring-logo-primary group-focus-visible:ring-offset-2 ${
        active
          ? "bg-logo-primary text-[#EDF4EC]" // a light icon on the dark green
          : "group-hover:bg-soft"
      }`}
    >
      <Icon size={20} strokeWidth={1.8} />
    </span>
    <span
      className={`max-w-full break-words ${active ? "text-logo-primary" : ""}`}
    >
      {label}
    </span>
  </button>
);

/** The phone app's four tabs, down the side of the window. */
export const Sidebar: React.FC<SidebarProps> = ({
  activeSection,
  onSectionChange,
}) => {
  const { t } = useTranslation();
  // Settings opens again where it was left.
  const lastSetting = React.useRef<SidebarSection>("general");
  const inSettings = isSetting(activeSection);
  if (inSettings) lastSetting.current = activeSection;

  return (
    <nav className="flex h-full w-[108px] shrink-0 flex-col items-center gap-4 overflow-y-auto bg-field px-1.5 py-5">
      <div className="mb-2 flex flex-col items-center font-display text-[21px] leading-[24px] font-semibold">
        <LipiMark size={34} className="text-logo-primary" />
        {/* eslint-disable-next-line i18next/no-literal-string */}
        <span>Lipi</span>
      </div>
      {SECTIONS.filter((section) => section.tab).map((section) => (
        <Tab
          key={section.id}
          label={t(section.labelKey)}
          icon={section.icon}
          active={activeSection === section.id}
          onClick={() => onSectionChange(section.id)}
        />
      ))}
      <Tab
        label={t("sidebar.settings")}
        icon={Settings}
        active={inSettings}
        onClick={() => onSectionChange(lastSetting.current)}
      />
    </nav>
  );
};

/** The Settings tab's sections; only their icons in a narrow window. */
export const SettingsList: React.FC<SidebarProps> = ({
  activeSection,
  onSectionChange,
}) => {
  const { t } = useTranslation();
  const { settings } = useSettings();
  const { known } = useKnownApps();

  return (
    <nav
      aria-label={t("sidebar.settings")}
      className="flex w-[72px] shrink-0 flex-col gap-1 overflow-y-auto py-6 ps-4 min-[900px]:w-[236px] min-[900px]:ps-6 min-[900px]:py-8"
    >
      <h1 className="mb-3 hidden px-2 font-display text-[32px] leading-[40px] font-semibold min-[900px]:block">
        {t("sidebar.settings")}
      </h1>
      {SECTIONS.filter(
        (section) => !section.tab && section.enabled(settings, known !== null),
      ).map((section) => {
        const Icon = section.icon;
        const active = activeSection === section.id;
        const label = t(section.labelKey);
        return (
          <button
            key={section.id}
            type="button"
            title={label}
            aria-label={label}
            aria-current={active ? "page" : undefined}
            onClick={() => onSectionChange(section.id)}
            className={`flex w-full shrink-0 cursor-pointer items-center justify-center gap-3 rounded-panel p-2 text-start min-[900px]:justify-start text-[15px] font-semibold transition-colors focus:outline-none focus-visible:ring-2 focus-visible:ring-logo-primary focus-visible:ring-inset ${
              active ? "bg-soft" : "hover:bg-soft/60"
            }`}
          >
            <span
              className={`flex size-9 shrink-0 items-center justify-center rounded-full ${active ? "bg-logo-primary text-[#EDF4EC]" : "bg-side"}`}
            >
              <Icon size={19} strokeWidth={1.8} />
            </span>
            <span className="hidden min-w-0 break-words min-[900px]:block">
              {label}
            </span>
          </button>
        );
      })}
    </nav>
  );
};
