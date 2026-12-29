type Ink = "gold" | "cyan" | "pink" | "purple" | "amber" | "win";
export type SkinManifest = Record<
  string,
  { accent: Ink; secondary: Ink; emblem: string; path: string }
>;
export const comicPopSkin: SkinManifest = {
  barbarian: {
    accent: "gold",
    secondary: "pink",
    emblem: "axe",
    path: "M10 55L45 8M20 14L33 5L58 28L50 44Z",
  },
  "moon-elf": {
    accent: "cyan",
    secondary: "purple",
    emblem: "moon",
    path: "M45 7A27 27 0 1 0 56 42Q19 43 45 7Z",
  },
  pyromancer: {
    accent: "pink",
    secondary: "win",
    emblem: "flame",
    path: "M29 4Q62 25 48 49Q32 63 16 49Q5 37 14 20L25 32Z",
  },
  "shadow-thief": {
    accent: "purple",
    secondary: "amber",
    emblem: "key",
    path: "M28 34A16 16 0 1 1 37 41L21 57H7V46H16V39Z M42 19L46 23",
  },
  monk: {
    accent: "win",
    secondary: "gold",
    emblem: "ring",
    path: "M32 7A25 25 0 1 1 31 7ZM32 19A13 13 0 1 0 33 19Z",
  },
  paladin: {
    accent: "amber",
    secondary: "cyan",
    emblem: "shield",
    path: "M7 13L32 5L57 13Q56 45 32 58Q7 45 7 13ZM32 8V53",
  },
  ninja: {
    accent: "gold",
    secondary: "pink",
    emblem: "star",
    path: "M32 4L40 23L60 24L45 38L50 58L32 47L14 58L19 38L4 24L24 23Z",
  },
  treant: {
    accent: "cyan",
    secondary: "purple",
    emblem: "leaf",
    path: "M12 49Q-1 16 56 6Q58 64 12 49L40 24L6 58",
  },
  gunslinger: {
    accent: "pink",
    secondary: "win",
    emblem: "sun",
    path: "M32 5L40 18L57 15L50 32L58 48L40 46L32 59L24 46L6 48L14 32L7 15L24 18Z M32 23A9 9 0 1 0 33 23Z",
  },
  samurai: {
    accent: "purple",
    secondary: "amber",
    emblem: "blade",
    path: "M6 58L23 41M10 30L34 54M15 35L43 7L58 5L55 21L29 48Z",
  },
  tactician: {
    accent: "win",
    secondary: "gold",
    emblem: "grid",
    path: "M8 8H56V56H8ZM24 9V56M40 9V56M8 24H56M8 40H56",
  },
  huntress: {
    accent: "amber",
    secondary: "cyan",
    emblem: "paw",
    path: "M10 48Q32 7 54 48Q54 58 32 53Q10 58 10 48ZM10 25L8 19M25 16V9M40 16V9M54 25L56 19",
  },
  "cursed-pirate": {
    accent: "gold",
    secondary: "pink",
    emblem: "anchor",
    path: "M32 21A8 8 0 1 1 33 21ZM32 21V57M17 30H47M6 38Q32 76 58 38L48 41M6 38L16 41",
  },
  artificer: {
    accent: "cyan",
    secondary: "purple",
    emblem: "gear",
    path: "M24 5H40L42 14L52 13L59 28L51 35L55 45L43 56L32 51L21 56L9 45L13 35L5 28L12 13L22 14ZM32 23A9 9 0 1 1 31 23Z",
  },
  seraph: {
    accent: "pink",
    secondary: "win",
    emblem: "wing",
    path: "M7 54L13 22L58 6L49 25L30 31L47 31L37 43L23 44L30 49Z",
  },
  "vampire-lord": {
    accent: "purple",
    secondary: "amber",
    emblem: "drop",
    path: "M32 5Q-12 57 32 58Q76 57 32 5ZM20 38L25 46",
  },
  "black-panther": {
    accent: "win",
    secondary: "gold",
    emblem: "wave",
    path: "M5 49Q20 1 56 16Q25 19 44 38L58 33Q46 63 5 49Z",
  },
  "captain-marvel": {
    accent: "amber",
    secondary: "cyan",
    emblem: "comet",
    path: "M58 6L41 49A20 20 0 1 1 15 22ZM13 51L29 34",
  },
  "black-widow": {
    accent: "gold",
    secondary: "pink",
    emblem: "knot",
    path: "M6 32L32 6L58 32L32 58ZM18 19L45 46M18 45L45 19",
  },
  "doctor-strange": {
    accent: "cyan",
    secondary: "purple",
    emblem: "clock",
    path: "M32 6A26 26 0 1 1 31 6ZM32 16V33L46 40",
  },
  loki: {
    accent: "pink",
    secondary: "win",
    emblem: "mirror",
    path: "M29 43A19 19 0 1 1 36 43L38 58H26ZM22 25L33 14M29 32L41 20",
  },
  "miles-morales": {
    accent: "purple",
    secondary: "amber",
    emblem: "bolt",
    path: "M34 5H54L38 26H53L16 59L24 36H10Z",
  },
  "scarlet-witch": {
    accent: "win",
    secondary: "gold",
    emblem: "spiral",
    path: "M33 32Q30 27 26 34Q24 45 39 43Q58 35 44 20Q24 5 12 27Q5 56 36 58Q63 55 56 19",
  },
  thor: {
    accent: "amber",
    secondary: "cyan",
    emblem: "cloud",
    path: "M15 50A12 12 0 0 1 14 26A18 18 0 0 1 49 23A14 14 0 0 1 50 50Z",
  },
};
