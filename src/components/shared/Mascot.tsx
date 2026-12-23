import React from "react";
import LipiMark from "../icons/LipiMark";

interface MascotProps {
  /** Height in px. */
  size: number;
  /** Wave once on arrival, or bounce (re-key it to play again). */
  animation?: "wave" | "slap" | null;
}

/** Lipi's mark on its green disc, as the phone's bubble shows it. */
export const Mascot: React.FC<MascotProps> = ({ size, animation = null }) => (
  <span
    style={{ width: size, height: size }}
    className={`flex items-center justify-center rounded-full bg-logo-primary text-[#EDF4EC] select-none ${animation === "wave" ? "animate-wave" : animation === "slap" ? "animate-slap" : ""}`}
  >
    <LipiMark size={size * 0.62} />
  </span>
);
