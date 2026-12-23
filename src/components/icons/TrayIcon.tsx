import LipiMark from "./LipiMark";

/** The tray icon, as src-tauri/resources/tray_*.png; uses currentColor like a macOS template image. */
type TrayIconState = "idle" | "recording" | "transcribing";

// Bars as [x, height], centred on the icon's middle line.
const BARS: Record<Exclude<TrayIconState, "idle">, [number, number][]> = {
  recording: [
    [18, 10],
    [25, 22],
    [32, 16],
    [39, 22],
    [46, 10],
  ],
  transcribing: [
    [14, 8],
    [26, 14],
    [38, 10],
    [50, 6],
  ],
};

const TrayIcon = ({
  state,
  size,
}: {
  state: TrayIconState;
  size: number | string;
}) =>
  state === "idle" ? (
    <LipiMark size={size} />
  ) : (
    <svg
      width={size}
      height={size}
      viewBox="0 0 64 64"
      className="fill-none stroke-current"
      strokeWidth="5"
      strokeLinecap="round"
      xmlns="http://www.w3.org/2000/svg"
    >
      {state === "recording" && <circle cx="32" cy="32" r="28" />}
      {BARS[state].map(([x, height]) => (
        <path key={x} d={`M${x} ${32 - height / 2}v${height}`} />
      ))}
    </svg>
  );

export default TrayIcon;
