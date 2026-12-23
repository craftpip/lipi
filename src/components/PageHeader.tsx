import React from "react";
import { useReady } from "@/hooks/useReady";

/** Where dictation runs, while it is ready there; nothing when it isn't. */
const ReadyPill: React.FC = () => {
  const { ready, label } = useReady();
  if (!ready) return null;
  return (
    <div className="flex h-9 shrink-0 items-center gap-2 rounded-full bg-white px-3.5 text-small font-semibold">
      <span className="size-2 rounded-full bg-[#1d8a57]" aria-hidden="true" />
      {label}
    </div>
  );
};

/** The title of a page, across from where dictation runs. */
export const PageHeader: React.FC<{ title: string }> = ({ title }) => (
  <header className="mx-auto flex w-full max-w-3xl shrink-0 flex-wrap items-center justify-between gap-x-4 gap-y-2">
    <h1 className="font-display text-[32px] leading-[40px] font-semibold">
      {title}
    </h1>
    <ReadyPill />
  </header>
);
