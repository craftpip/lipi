import { useCallback, useEffect, useState } from "react";
import { commands, type KnownApp } from "@/bindings";

/**
 * The apps the desktop tells Lipi about; null until it does, and for good
 * where it doesn't tell which app is in front.
 */
export const useKnownApps = () => {
  const [known, setKnown] = useState<KnownApp[] | null>(null);
  const refresh = useCallback(async () => {
    setKnown(await commands.getKnownApps());
  }, []);
  // Right after a start, the desktop hasn't told Lipi its windows yet.
  const [tries, setTries] = useState(0);
  useEffect(() => {
    if (known || tries > 10) return;
    const timer = setTimeout(
      () => {
        refresh().catch(console.error);
        setTries(tries + 1);
      },
      tries ? 1000 : 0,
    );
    return () => clearTimeout(timer);
  }, [known, tries, refresh]);

  return { known, refresh };
};
