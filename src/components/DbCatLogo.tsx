import { useId } from "react";

interface DbCatLogoProps {
  size?: number;
  withBackground?: boolean;
  className?: string;
}

export function DbCatLogo({ size = 28, withBackground = true, className }: DbCatLogoProps) {
  const rawId = useId();
  const uid = `dbcat-${rawId.replace(/[^a-zA-Z0-9_-]/g, "")}`;

  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      width={size}
      height={size}
      viewBox="0 0 128 128"
      fill="none"
      role="img"
      aria-label="DbCat"
      className={className}
    >
      <defs>
        <linearGradient id={`${uid}-bg`} x1="0" y1="0" x2="128" y2="128" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#1a243d" />
          <stop offset="55%" stopColor="#101729" />
          <stop offset="100%" stopColor="#0a0f1d" />
        </linearGradient>
        <radialGradient id={`${uid}-glow`} cx="64" cy="34" r="48" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#38bdf8" stopOpacity="0.42" />
          <stop offset="100%" stopColor="#38bdf8" stopOpacity="0" />
        </radialGradient>
        <linearGradient id={`${uid}-cap`} x1="30" y1="20" x2="98" y2="68" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#7dd3fc" />
          <stop offset="48%" stopColor="#38bdf8" />
          <stop offset="100%" stopColor="#0284c7" />
        </linearGradient>
        <linearGradient id={`${uid}-band1`} x1="30" y1="61" x2="98" y2="89" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#38bdf8" />
          <stop offset="55%" stopColor="#0ea5e9" />
          <stop offset="100%" stopColor="#0369a1" />
        </linearGradient>
        <linearGradient id={`${uid}-band2`} x1="30" y1="82" x2="98" y2="110" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#0ea5e9" />
          <stop offset="55%" stopColor="#0284c7" />
          <stop offset="100%" stopColor="#1d4ed8" />
        </linearGradient>
      </defs>
      {withBackground && (
        <>
          <rect x="4" y="4" width="120" height="120" rx="28" fill={`url(#${uid}-bg)`} />
          <ellipse cx="64" cy="34" rx="46" ry="28" fill={`url(#${uid}-glow)`} />
          <rect
            x="4.75"
            y="4.75"
            width="118.5"
            height="118.5"
            rx="27.25"
            fill="none"
            stroke="#ffffff"
            strokeOpacity="0.12"
            strokeWidth="1.5"
          />
        </>
      )}
      <g transform={withBackground ? undefined : "translate(-6,-6) scale(1.095)"}>
        <path
          d="M 30 81 C 30 90 45 96 64 96 C 83 96 98 90 98 81 L 98 94 C 98 103 83 109 64 109 C 45 109 30 103 30 94 Z"
          fill={`url(#${uid}-band2)`}
        />
        <path
          d="M 30 60 C 30 69 45 75 64 75 C 83 75 98 69 98 60 L 98 73 C 98 82 83 88 64 88 C 45 88 30 82 30 73 Z"
          fill={`url(#${uid}-band1)`}
        />
        <path
          d="M 31.5 61.5 C 33 70 46 75.5 64 75.5 C 82 75.5 95 70 96.5 61.5"
          stroke="#e0f2fe"
          strokeOpacity="0.35"
          strokeWidth="1.2"
          fill="none"
        />
        <path
          d="M 31.5 82.5 C 33 91 46 96.5 64 96.5 C 82 96.5 95 91 96.5 82.5"
          stroke="#e0f2fe"
          strokeOpacity="0.35"
          strokeWidth="1.2"
          fill="none"
        />
        <path
          d="M 30 45 L 30 26 C 30 20 36 17.5 40.5 21 L 51 30.5 C 55 29.5 59.4 29 64 29 C 68.6 29 73 29.5 77 30.5 L 87.5 21 C 92 17.5 98 20 98 26 L 98 52 C 98 61 83 67 64 67 C 45 67 30 61 30 52 Z"
          fill={`url(#${uid}-cap)`}
        />
        <path d="M 35.5 37 L 35.5 27.5 L 44 34.5 Z" fill="#0b1222" opacity="0.28" />
        <path d="M 92.5 37 L 92.5 27.5 L 84 34.5 Z" fill="#0b1222" opacity="0.28" />
        <path
          d="M 43 44.5 C 43 41.5 46.5 40.5 51.5 42.2 C 54.5 43.2 55.5 45.2 55 47 C 54.3 49.2 50.8 50 46.8 48.8 C 44 48 43 46.4 43 44.5 Z"
          fill="#0b1222"
        />
        <path
          d="M 85 44.5 C 85 41.5 81.5 40.5 76.5 42.2 C 73.5 43.2 72.5 45.2 73 47 C 73.7 49.2 77.2 50 81.2 48.8 C 84 48 85 46.4 85 44.5 Z"
          fill="#0b1222"
        />
        <circle cx="50.8" cy="44.6" r="1.6" fill="#e0f2fe" />
        <circle cx="77.2" cy="44.6" r="1.6" fill="#e0f2fe" />
        <path d="M 60.5 51.5 L 67.5 51.5 L 64 55.5 Z" fill="#0b1222" opacity="0.85" />
      </g>
    </svg>
  );
}
