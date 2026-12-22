// Lipi's mark alone: the hand-drawn opening quote mark, in the current colour, for icon-sized places such as the
// sidebar. The same path as HandyTextLogo's.
const LipiMark = ({
  width,
  height,
  size,
  className,
}: {
  width?: number | string;
  height?: number | string;
  size?: number | string;
  className?: string;
}) => (
  <svg
    width={width ?? size ?? 24}
    height={height ?? size ?? 24}
    className={className}
    viewBox="25 19 56 56"
    fill="currentColor"
    xmlns="http://www.w3.org/2000/svg"
    aria-hidden="true"
  >
    <path d="M44 25.4C36.5 32.5 27.9 43 28 59.5C28 66.5 32.6 70.6 38.2 70.4C43.8 70.2 47.6 66.4 47.2 61.2C46.8 56 42.4 52.4 37.4 52.3C35.9 52.3 34.6 52.5 33.6 52.9C34.6 44 40.5 36.4 47.9 29.3C50.9 26.4 47.2 22.4 44 25.4ZM71.6 23.3C63.6 30.6 56.4 42.5 56.3 57C56.3 64.6 60.4 69.4 65.6 69.3C71 69.1 74.9 64.4 74.6 58.6C74.3 53.3 70.6 49.7 66 49.8C64.3 49.8 62.9 50.2 61.7 50.9C62.9 42.2 68.3 34.4 75.6 27.2C78.6 24.2 74.8 20.3 71.6 23.3Z" />
  </svg>
);

export default LipiMark;
