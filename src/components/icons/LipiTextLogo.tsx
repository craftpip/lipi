// Lipi's mark and name: the hand-drawn opening quote mark in the Palm leaf green, then "Lipi" in Gabarito.
const LipiTextLogo = ({
  width,
  height,
  className,
}: {
  width?: number;
  height?: number;
  className?: string;
}) => {
  return (
    <svg
      width={width}
      height={height}
      className={className}
      viewBox="0 0 120 32"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      role="img"
      aria-label="Lipi"
    >
      <g transform="translate(16 16) scale(0.52) translate(-53.25 -45.45)">
        <path
          fill="#17573D"
          d="M44 25.4C36.5 32.5 27.9 43 28 59.5C28 66.5 32.6 70.6 38.2 70.4C43.8 70.2 47.6 66.4 47.2 61.2C46.8 56 42.4 52.4 37.4 52.3C35.9 52.3 34.6 52.5 33.6 52.9C34.6 44 40.5 36.4 47.9 29.3C50.9 26.4 47.2 22.4 44 25.4ZM71.6 23.3C63.6 30.6 56.4 42.5 56.3 57C56.3 64.6 60.4 69.4 65.6 69.3C71 69.1 74.9 64.4 74.6 58.6C74.3 53.3 70.6 49.7 66 49.8C64.3 49.8 62.9 50.2 61.7 50.9C62.9 42.2 68.3 34.4 75.6 27.2C78.6 24.2 74.8 20.3 71.6 23.3Z"
        />
      </g>
      <text
        x="38"
        y="25"
        fill="#10291F"
        style={{
          fontFamily: "Gabarito, sans-serif",
          fontWeight: 600,
          fontSize: 28,
        }}
      >
        Lipi
      </text>
    </svg>
  );
};

export default LipiTextLogo;
