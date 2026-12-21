// Lipi's mark and name (Palm leaf): a green pill holding a lime line, dot and line, then "Lipi" in Gabarito. The
// component keeps its upstream name so merges stay simple.
const HandyTextLogo = ({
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
      <rect x="0" y="6" width="42" height="20" rx="10" fill="#17573D" />
      <rect x="7" y="14.5" width="10" height="3" rx="1.5" fill="#D3F36B" />
      <circle cx="21" cy="16" r="2.5" fill="#D3F36B" />
      <rect x="25" y="14.5" width="10" height="3" rx="1.5" fill="#D3F36B" />
      <text
        x="52"
        y="25"
        fill="#10291F"
        style={{ fontFamily: "Gabarito, sans-serif", fontWeight: 600, fontSize: 28 }}
      >
        Lipi
      </text>
    </svg>
  );
};

export default HandyTextLogo;
