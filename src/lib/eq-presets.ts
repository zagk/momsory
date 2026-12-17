// 10 bands matching audio-core EQ_FREQS (31 Hz .. 16 kHz).
export const EQ_FREQ_LABELS = [
  "31",
  "62",
  "125",
  "250",
  "500",
  "1K",
  "2K",
  "4K",
  "8K",
  "16K",
] as const;

export const EQ_GAIN_LIMIT_DB = 12;

export interface EqPreset {
  id: string;
  label: string;
  gains: number[];
}

export const EQ_PRESETS: EqPreset[] = [
  { id: "flat", label: "Flat", gains: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0] },
  { id: "rock", label: "Rock", gains: [5, 4, 2, -1, -2, 0, 3, 5, 6, 5] },
  { id: "pop", label: "Pop", gains: [-1, 1, 3, 4, 3, 1, -1, -1, 0, 1] },
  { id: "jazz", label: "Jazz", gains: [3, 2, 1, 2, -1, -1, 0, 2, 3, 4] },
  { id: "classical", label: "Classical", gains: [4, 3, 2, 0, -1, -1, 0, 2, 3, 4] },
  { id: "bass", label: "Bass Boost", gains: [8, 7, 5, 2, 0, 0, 0, 0, 0, 0] },
  { id: "vocal", label: "Vocal", gains: [-2, -1, 0, 3, 5, 5, 4, 2, 0, -1] },
  { id: "electronic", label: "Electronic", gains: [5, 4, 1, -2, -1, 2, 4, 4, 5, 4] },
];
