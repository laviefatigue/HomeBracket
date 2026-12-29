import { useMemo } from "react";

/**
 * Deterministic, locally generated 21x21 QR-style matrix for previews and
 * offline fixture states. Live views use the server's same-origin SVG
 * endpoints (.../join-qr.svg). No third-party service is ever contacted.
 */

const SIZE = 21;
const QUIET = 4;

function seedFromText(text: string): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i += 1) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h >>> 0;
}

export interface LocalQrProps {
  /** Any stable string (event id, recovery id) to pick the data pattern. */
  seed?: string;
  /** When true, the SVG carries role="img" and an accessible label. */
  label?: string;
  className?: string;
}

export function buildLocalQrPath(seed = "homebracket"): string {
  const dark: boolean[][] = Array.from({ length: SIZE }, () =>
    Array<boolean>(SIZE).fill(false),
  );
  const reserved: boolean[][] = Array.from({ length: SIZE }, () =>
    Array<boolean>(SIZE).fill(false),
  );
  const mark = (row: number, col: number, value: boolean) => {
    if (row < 0 || col < 0 || row >= SIZE || col >= SIZE) return;
    reserved[row]![col] = true;
    dark[row]![col] = value;
  };
  const finder = (top: number, left: number) => {
    for (let row = -1; row <= 7; row += 1) {
      for (let col = -1; col <= 7; col += 1) {
        const inside = row >= 0 && row <= 6 && col >= 0 && col <= 6;
        const border =
          inside && (row === 0 || row === 6 || col === 0 || col === 6);
        const core = row >= 2 && row <= 4 && col >= 2 && col <= 4;
        mark(top + row, left + col, border || core);
      }
    }
  };
  finder(0, 0);
  finder(0, SIZE - 7);
  finder(SIZE - 7, 0);

  // Timing tracks along row 6 and column 6.
  for (let i = 8; i < SIZE - 8; i += 1) {
    mark(6, i, i % 2 === 0);
    mark(i, 6, i % 2 === 0);
  }

  let state = seedFromText(seed) || 0x1f2e3d4c;
  const next = () => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return state / 4294967296;
  };
  for (let row = 0; row < SIZE; row += 1) {
    for (let col = 0; col < SIZE; col += 1) {
      if (reserved[row]![col]) continue;
      dark[row]![col] = next() < 0.47;
    }
  }

  let path = "";
  for (let row = 0; row < SIZE; row += 1) {
    for (let col = 0; col < SIZE; col += 1) {
      if (dark[row]![col]) path += `M${col + QUIET} ${row + QUIET}h1v1h-1z`;
    }
  }
  return path;
}

export function LocalQr({ seed = "homebracket", label, className }: LocalQrProps) {
  const path = useMemo(() => buildLocalQrPath(seed), [seed]);
  return (
    <svg
      className={className ?? "local-qr"}
      viewBox="0 0 29 29"
      role={label ? "img" : "presentation"}
      aria-label={label}
      aria-hidden={label ? undefined : true}
      shapeRendering="crispEdges"
      focusable="false"
    >
      <rect width="29" height="29" fill="#fffaf0" />
      <path d={path} fill="#14121d" />
    </svg>
  );
}

export default LocalQr;
